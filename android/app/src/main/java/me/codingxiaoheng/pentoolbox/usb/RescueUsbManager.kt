package me.codingxiaoheng.pentoolbox.usb

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbManager
import android.os.Build
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import me.codingxiaoheng.pentoolbox.core.AdbRsaAuthenticator
import me.codingxiaoheng.pentoolbox.core.BootProgressCallback
import me.codingxiaoheng.pentoolbox.core.DetectedUsbDevice
import me.codingxiaoheng.pentoolbox.core.NativeBridge
import me.codingxiaoheng.pentoolbox.core.UsbDeviceMode
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap

class RescueUsbManager(
    private val context: Context,
    private val adbAuth: AdbRsaAuthenticator,
) {
    private val usbManager = context.getSystemService(Context.USB_SERVICE) as UsbManager

    // Separate mutexes so MTP (iface 0) and ADB (iface 1) operations serialize per-interface
    // without blocking each other unnecessarily.
    val mtpMutex = Mutex()
    val adbMutex = Mutex()

    private val _currentDevice = MutableStateFlow<DetectedUsbDevice?>(null)
    val currentDevice: StateFlow<DetectedUsbDevice?> = _currentDevice.asStateFlow()

    private val _otgSwitchDisabled = MutableStateFlow(false)
    val otgSwitchDisabled: StateFlow<Boolean> = _otgSwitchDisabled.asStateFlow()

    private val _otherUsbSummary = MutableStateFlow<String?>(null)
    val otherUsbSummary: StateFlow<String?> = _otherUsbSummary.asStateFlow()

    private val pendingPermissions = ConcurrentHashMap<String, CompletableDeferred<Boolean>>()
    private var receiverRegistered = false

    private val usbReceiver = object : BroadcastReceiver() {
        override fun onReceive(ctx: Context, intent: Intent) {
            val device = intent.usbDeviceExtra()
            when (intent.action) {
                ACTION_USB_PERMISSION -> {
                    val granted = intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)
                    if (device != null) {
                        pendingPermissions.remove(device.deviceName)?.complete(granted)
                    } else {
                        pendingPermissions.values.forEach { it.complete(granted) }
                        pendingPermissions.clear()
                    }
                    refreshDevice()
                }
                UsbManager.ACTION_USB_DEVICE_ATTACHED,
                UsbManager.ACTION_USB_DEVICE_DETACHED -> {
                    refreshDevice()
                }
            }
        }
    }

    fun register() {
        if (receiverRegistered) return
        val filter = IntentFilter().apply {
            addAction(ACTION_USB_PERMISSION)
            addAction(UsbManager.ACTION_USB_DEVICE_ATTACHED)
            addAction(UsbManager.ACTION_USB_DEVICE_DETACHED)
        }
        ContextCompat.registerReceiver(context, usbReceiver, filter, ContextCompat.RECEIVER_EXPORTED)
        receiverRegistered = true
        refreshDevice()
    }

    fun unregister() {
        if (!receiverRegistered) return
        try {
            context.unregisterReceiver(usbReceiver)
        } catch (_: Exception) {
        }
        receiverRegistered = false
        pendingPermissions.values.forEach { it.cancel() }
        pendingPermissions.clear()
    }

    fun findPrimaryUsbDevice(): UsbDevice? {
        val candidates = usbManager.deviceList.values.filter { isCandidate(it) }
        if (candidates.isEmpty()) return null
        return candidates.minByOrNull { dev ->
            val mode = inspectQuick(dev)?.mode
            when (mode) {
                UsbDeviceMode.Maskrom -> 0
                UsbDeviceMode.Fastboot -> 1
                UsbDeviceMode.Loader -> 2
                UsbDeviceMode.RescueMtpAdb -> 3
                UsbDeviceMode.StockAdb -> 4
                null -> 5
            }
        }
    }

    private fun isCandidate(dev: UsbDevice): Boolean {
        if (dev.vendorId == 0x2207) return true
        if (dev.vendorId == 0x18d1 && (dev.productId == 0x4d00 || dev.productId == 0x4ee0)) return true
        for (i in 0 until dev.interfaceCount) {
            val intf = dev.getInterface(i)
            if (intf.interfaceClass == 0xFF && intf.interfaceSubclass == 0x42 &&
                (intf.interfaceProtocol == 0x01 || intf.interfaceProtocol == 0x03)
            ) {
                return true
            }
        }
        return false
    }

    private fun inspectQuick(dev: UsbDevice): DetectedUsbDevice? {
        val hasPerm = usbManager.hasPermission(dev)
        if (hasPerm) {
            val conn = try {
                usbManager.openDevice(dev)
            } catch (_: Exception) {
                null
            }
            if (conn != null) {
                try {
                    val raw = conn.rawDescriptors
                    if (raw != null && raw.size >= 18) {
                        val json = NativeBridge.nativeInspectDevice(
                            raw,
                            dev.manufacturerName.orEmpty(),
                            dev.productName.orEmpty(),
                            safeSerial(dev, conn),
                        )
                        val parsed = NativeBridge.parseDeviceInfo(json, dev.deviceName, true)
                        if (parsed.isSuccess) return parsed.getOrNull()
                    }
                } finally {
                    conn.close()
                }
            }
        }

        val triples = IntArray(dev.interfaceCount * 3)
        for (i in 0 until dev.interfaceCount) {
            val intf = dev.getInterface(i)
            triples[i * 3] = intf.interfaceClass
            triples[i * 3 + 1] = intf.interfaceSubclass
            triples[i * 3 + 2] = intf.interfaceProtocol
        }
        val hintJson = NativeBridge.nativeClassifyHint(dev.vendorId, dev.productId, triples)
        return NativeBridge.parseDeviceInfo(hintJson, dev.deviceName, hasPerm).getOrNull()?.copy(
            product = dev.productName,
            serial = if (hasPerm) safeSerial(dev, null) else null,
        )
    }

    fun refreshDevice(): DetectedUsbDevice? {
        _otgSwitchDisabled.value = OtgHelper.isOtgSwitchDisabled(context)
        val dev = findPrimaryUsbDevice()?.let { inspectQuick(it) }
        _currentDevice.value = dev
        _otherUsbSummary.value = if (dev == null) {
            val all = usbManager.deviceList.values
            if (all.isNotEmpty()) {
                all.joinToString(", ") {
                    "%04x:%04x (%s)".format(it.vendorId, it.productId, it.productName ?: "USB Device")
                }
            } else {
                null
            }
        } else {
            null
        }
        return dev
    }

    private fun safeSerial(dev: UsbDevice, conn: UsbDeviceConnection?): String {
        return try {
            if (conn != null) conn.serial.orEmpty() else dev.serialNumber.orEmpty()
        } catch (_: SecurityException) {
            ""
        }
    }

    suspend fun requestPermissionForCurrent(): Boolean {
        val dev = findPrimaryUsbDevice() ?: return false
        return ensurePermission(dev)
    }

    suspend fun ensurePermission(device: UsbDevice): Boolean {
        if (usbManager.hasPermission(device)) return true
        val existing = pendingPermissions[device.deviceName]
        if (existing != null && existing.isActive) {
            return withTimeoutOrNull(60_000L) { existing.await() } ?: false
        }
        val deferred = CompletableDeferred<Boolean>()
        pendingPermissions[device.deviceName] = deferred
        val explicitIntent = Intent(ACTION_USB_PERMISSION).setPackage(context.packageName)
        val flags = PendingIntent.FLAG_UPDATE_CURRENT or
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0
        val pi = PendingIntent.getBroadcast(context, device.deviceName.hashCode(), explicitIntent, flags)
        usbManager.requestPermission(device, pi)
        val granted = withTimeoutOrNull(60_000L) { deferred.await() } ?: false
        pendingPermissions.remove(device.deviceName, deferred)
        refreshDevice()
        return granted
    }

    suspend fun <T> withOpenedDevice(
        mutex: Mutex,
        requirePermissionPrompt: Boolean = false,
        block: (conn: UsbDeviceConnection, rawDesc: ByteArray, usbDevice: UsbDevice) -> Result<T>,
    ): Result<T> = withContext(Dispatchers.IO) {
        mutex.withLock {
            val usbDevice = findPrimaryUsbDevice()
                ?: return@withLock Result.failure(Exception("未检测到已连接的 Rockchip / ADB 设备"))
            if (!usbManager.hasPermission(usbDevice)) {
                if (!requirePermissionPrompt) {
                    return@withLock Result.failure(Exception("尚未授予 USB 访问权限，请先点击授权"))
                }
                val ok = ensurePermission(usbDevice)
                if (!ok) {
                    return@withLock Result.failure(Exception("用户拒绝或超时未授予 USB 访问权限"))
                }
            }
            val conn = usbManager.openDevice(usbDevice)
                ?: return@withLock Result.failure(Exception("无法打开 USB 设备连接（openDevice 返回 null）"))
            try {
                val raw = conn.rawDescriptors
                    ?: return@withLock Result.failure(Exception("无法读取 USB 原始描述符"))
                block(conn, raw, usbDevice)
            } finally {
                conn.close()
            }
        }
    }

    suspend fun bootToRescue(
        profilesDir: String,
        explicitProfileId: String?,
        onProgress: (percent: Int, message: String) -> Unit,
    ): Result<String> = withContext(Dispatchers.IO) {
        onProgress(5, "正在扫描已连接的 Rockchip / ADB 设备...")
        var activeMs = 0L
        val maxActiveMs = 90_000L
        var lastTick = System.currentTimeMillis()

        var selectedProfileId: String? = explicitProfileId
        var triggeredAdb = false
        var triggeredLoaderReset = false
        var uploadedMaskrom = false
        var bootedFastboot = false

        while (activeMs <= maxActiveMs) {
            val now = System.currentTimeMillis()
            activeMs += (now - lastTick).coerceAtLeast(0L)
            lastTick = now
            if (activeMs > maxActiveMs) {
                break
            }

            val usbDevice = findPrimaryUsbDevice()
            if (usbDevice == null) {
                _currentDevice.value = null
                delay(350)
                continue
            }

            if (!usbManager.hasPermission(usbDevice)) {
                onProgress(
                    when {
                        bootedFastboot -> 93
                        uploadedMaskrom -> 64
                        triggeredLoaderReset -> 28
                        else -> 8
                    },
                    "请求 USB 访问权限 (${"%04x:%04x".format(usbDevice.vendorId, usbDevice.productId)})..."
                )
                val granted = ensurePermission(usbDevice)
                // Pause timeout accounting while waiting on user permission dialog
                lastTick = System.currentTimeMillis()
                if (!granted) {
                    return@withContext Result.failure(Exception("未获得 USB 设备访问权限"))
                }
            }

            val info = inspectQuick(usbDevice)
            _currentDevice.value = info
            if (info == null) {
                delay(350)
                continue
            }

            when {
                info.mode == UsbDeviceMode.RescueMtpAdb -> {
                    val label = selectedProfileId ?: info.product ?: "generic"
                    onProgress(100, "救援模式 MTP + Root ADB 已就绪 (${info.vidPidHex}, $label)")
                    return@withContext Result.success(label)
                }

                info.mode == UsbDeviceMode.StockAdb && bootedFastboot -> {
                    return@withContext Result.failure(
                        Exception("设备已重启回正常系统 (${info.vidPidHex})，未能进入救援模式")
                    )
                }

                info.mode == UsbDeviceMode.Loader && bootedFastboot -> {
                    return@withContext Result.failure(
                        Exception("设备已进入 Rockusb Loader，未能启动救援内核")
                    )
                }

                info.mode == UsbDeviceMode.StockAdb && !triggeredAdb -> {
                    triggeredAdb = true
                    onProgress(12, "检测到正常系统 ADB (${info.vidPidHex})，正在重启进 Loader...")
                    val res = withOpenedDevice(adbMutex, requirePermissionPrompt = true) { conn, raw, dev ->
                        val json = NativeBridge.nativeStageStockAdbToLoader(
                            conn.fileDescriptor,
                            raw,
                            dev.manufacturerName.orEmpty(),
                            dev.productName.orEmpty(),
                            safeSerial(dev, conn),
                            adbAuth,
                        )
                        NativeBridge.unwrap(json) { true }
                    }
                    if (res.isFailure) {
                        return@withContext Result.failure(res.exceptionOrNull()!!)
                    }
                    delay(1200)
                }

                info.mode == UsbDeviceMode.Loader && !triggeredLoaderReset -> {
                    triggeredLoaderReset = true
                    onProgress(22, "检测到 Rockusb Loader (${info.vidPidHex})，正在切入 Maskrom...")
                    val res = withOpenedDevice(mtpMutex, requirePermissionPrompt = true) { conn, raw, _ ->
                        val json = NativeBridge.nativeStageLoaderToMaskrom(
                            conn.fileDescriptor,
                            raw,
                            profilesDir,
                            selectedProfileId.orEmpty(),
                        )
                        NativeBridge.unwrap(json) { root -> root.getJSONObject("data") }
                    }
                    if (res.isFailure) {
                        return@withContext Result.failure(res.exceptionOrNull()!!)
                    }
                    val data: JSONObject = res.getOrThrow()
                    val chip = data.optString("chipInfo").ifEmpty { "unknown" }
                    val matched = data.optString("profileId").ifEmpty { null }
                    if (selectedProfileId == null && matched != null) {
                        selectedProfileId = matched
                    }
                    onProgress(26, "已触发 Loader -> Maskrom (chip=$chip, profile=${selectedProfileId ?: "auto"})")
                    delay(1200)
                }

                info.mode == UsbDeviceMode.Maskrom && !uploadedMaskrom -> {
                    val res = withOpenedDevice(mtpMutex, requirePermissionPrompt = true) { conn, raw, _ ->
                        val cb = object : BootProgressCallback {
                            override fun onProgress(percent: Int, message: String) {
                                onProgress(percent, message)
                            }
                        }
                        val json = NativeBridge.nativeStageMaskromUpload(
                            conn.fileDescriptor,
                            raw,
                            profilesDir,
                            selectedProfileId.orEmpty(),
                            cb,
                        )
                        NativeBridge.unwrap(json) { root -> root.getJSONObject("data") }
                    }
                    if (res.isFailure) {
                        return@withContext Result.failure(res.exceptionOrNull()!!)
                    }
                    val data = res.getOrThrow()
                    selectedProfileId = data.optString("profileId").ifEmpty { selectedProfileId }
                    uploadedMaskrom = true
                    delay(900)
                }

                info.mode == UsbDeviceMode.Fastboot && !bootedFastboot -> {
                    val res = withOpenedDevice(mtpMutex, requirePermissionPrompt = true) { conn, raw, _ ->
                        val cb = object : BootProgressCallback {
                            override fun onProgress(percent: Int, message: String) {
                                onProgress(percent, message)
                            }
                        }
                        val json = NativeBridge.nativeStageFastbootBoot(
                            conn.fileDescriptor,
                            raw,
                            profilesDir,
                            selectedProfileId.orEmpty(),
                            cb,
                        )
                        NativeBridge.unwrap(json) { root -> root.getJSONObject("data") }
                    }
                    if (res.isFailure) {
                        return@withContext Result.failure(res.exceptionOrNull()!!)
                    }
                    val data = res.getOrThrow()
                    selectedProfileId = data.optString("profileId").ifEmpty { selectedProfileId }
                    bootedFastboot = true
                    delay(1200)
                }

                else -> {
                    delay(300)
                }
            }
            lastTick = System.currentTimeMillis()
        }
        Result.failure(Exception("等待设备进入救援模式超时（90s）"))
    }

    private fun Intent.usbDeviceExtra(): UsbDevice? {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            getParcelableExtra(UsbManager.EXTRA_DEVICE, UsbDevice::class.java)
        } else {
            @Suppress("DEPRECATION")
            getParcelableExtra(UsbManager.EXTRA_DEVICE)
        }
    }

    companion object {
        const val ACTION_USB_PERMISSION = "me.codingxiaoheng.pentoolbox.USB_PERMISSION"
    }
}
