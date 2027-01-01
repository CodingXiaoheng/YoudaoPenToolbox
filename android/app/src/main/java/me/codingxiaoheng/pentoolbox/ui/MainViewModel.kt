package me.codingxiaoheng.pentoolbox.ui

import android.app.Application
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import me.codingxiaoheng.pentoolbox.core.AdbRsaAuthenticator
import me.codingxiaoheng.pentoolbox.core.AmrPackagePreview
import me.codingxiaoheng.pentoolbox.core.BreadcrumbNode
import me.codingxiaoheng.pentoolbox.core.DetectedUsbDevice
import me.codingxiaoheng.pentoolbox.core.InstalledAppsState
import me.codingxiaoheng.pentoolbox.core.InstalledPenApp
import me.codingxiaoheng.pentoolbox.core.MtpEntryItem
import me.codingxiaoheng.pentoolbox.core.NativeBridge
import me.codingxiaoheng.pentoolbox.core.ProfileAssetManager
import me.codingxiaoheng.pentoolbox.core.ProfileItem
import me.codingxiaoheng.pentoolbox.core.TransferProgressCallback
import me.codingxiaoheng.pentoolbox.core.TransferProgressState
import me.codingxiaoheng.pentoolbox.core.formatByteSize
import me.codingxiaoheng.pentoolbox.service.RescueForegroundService
import me.codingxiaoheng.pentoolbox.usb.OtgHelper
import me.codingxiaoheng.pentoolbox.usb.RescueUsbManager
import org.json.JSONObject

data class TextModalState(
    val title: String,
    val content: String,
    val editable: Boolean = false,
    val storageId: Long = 0L,
    val parentHandle: Long = 0L,
    val fileName: String = "",
)

data class TerminalLine(
    val prompt: String,
    val command: String,
    val output: String,
    val isError: Boolean = false,
)

class MainViewModel(app: Application) : AndroidViewModel(app) {
    private val adbAuth = AdbRsaAuthenticator(app)
    val profileManager = ProfileAssetManager(app)
    val usbManager = RescueUsbManager(app, adbAuth)

    val device: StateFlow<DetectedUsbDevice?> = usbManager.currentDevice
    val otgSwitchDisabled: StateFlow<Boolean> = usbManager.otgSwitchDisabled
    val otherUsbSummary: StateFlow<String?> = usbManager.otherUsbSummary

    private val _statusBanner = MutableStateFlow<String?>(null)
    val statusBanner: StateFlow<String?> = _statusBanner.asStateFlow()

    // Profiles & Boot state
    private val _profiles = MutableStateFlow<List<ProfileItem>>(emptyList())
    val profiles: StateFlow<List<ProfileItem>> = _profiles.asStateFlow()

    private val _selectedProfileId = MutableStateFlow<String?>(null) // null = auto
    val selectedProfileId: StateFlow<String?> = _selectedProfileId.asStateFlow()

    private val _bootBusy = MutableStateFlow(false)
    val bootBusy: StateFlow<Boolean> = _bootBusy.asStateFlow()

    private val _bootProgress = MutableStateFlow(0)
    val bootProgress: StateFlow<Int> = _bootProgress.asStateFlow()

    private val _bootLogs = MutableStateFlow<List<String>>(emptyList())
    val bootLogs: StateFlow<List<String>> = _bootLogs.asStateFlow()

    private val _slotDialogText = MutableStateFlow<String?>(null)
    val slotDialogText: StateFlow<String?> = _slotDialogText.asStateFlow()

    // Backup & Logs state (Storage 2)
    private val _backupLoading = MutableStateFlow(false)
    val backupLoading: StateFlow<Boolean> = _backupLoading.asStateFlow()

    private val _backupLogs = MutableStateFlow<List<MtpEntryItem>>(emptyList())
    val backupLogs: StateFlow<List<MtpEntryItem>> = _backupLogs.asStateFlow()

    private val _backupWholeImages = MutableStateFlow<List<MtpEntryItem>>(emptyList())
    val backupWholeImages: StateFlow<List<MtpEntryItem>> = _backupWholeImages.asStateFlow()

    private val _backupPartImages = MutableStateFlow<List<MtpEntryItem>>(emptyList())
    val backupPartImages: StateFlow<List<MtpEntryItem>> = _backupPartImages.asStateFlow()

    private val _transferState = MutableStateFlow<TransferProgressState?>(null)
    val transferState: StateFlow<TransferProgressState?> = _transferState.asStateFlow()

    private val _lastChecksum = MutableStateFlow<Pair<String, String>?>(null)
    val lastChecksum: StateFlow<Pair<String, String>?> = _lastChecksum.asStateFlow()

    // Explorer state (Storage 1)
    private val _explorerLoading = MutableStateFlow(false)
    val explorerLoading: StateFlow<Boolean> = _explorerLoading.asStateFlow()

    private val _breadcrumbs = MutableStateFlow(
        listOf(BreadcrumbNode("Partitions", NativeBridge.ROOT_PARENT_HANDLE))
    )
    val breadcrumbs: StateFlow<List<BreadcrumbNode>> = _breadcrumbs.asStateFlow()

    private val _explorerEntries = MutableStateFlow<List<MtpEntryItem>>(emptyList())
    val explorerEntries: StateFlow<List<MtpEntryItem>> = _explorerEntries.asStateFlow()

    private val _textModal = MutableStateFlow<TextModalState?>(null)
    val textModal: StateFlow<TextModalState?> = _textModal.asStateFlow()

    // Terminal state
    private val _terminalCwd = MutableStateFlow("/")
    val terminalCwd: StateFlow<String> = _terminalCwd.asStateFlow()

    private val _terminalBusy = MutableStateFlow(false)
    val terminalBusy: StateFlow<Boolean> = _terminalBusy.asStateFlow()

    private val _terminalHistory = MutableStateFlow<List<TerminalLine>>(emptyList())
    val terminalHistory: StateFlow<List<TerminalLine>> = _terminalHistory.asStateFlow()

    // App Manager state
    private val _appsLoading = MutableStateFlow(false)
    val appsLoading: StateFlow<Boolean> = _appsLoading.asStateFlow()

    private val _installedAppsState = MutableStateFlow<InstalledAppsState?>(null)
    val installedAppsState: StateFlow<InstalledAppsState?> = _installedAppsState.asStateFlow()

    private val _amrPreviews = MutableStateFlow<List<AmrPackagePreview>?>(null)
    val amrPreviews: StateFlow<List<AmrPackagePreview>?> = _amrPreviews.asStateFlow()

    private val _appActionBusy = MutableStateFlow(false)
    val appActionBusy: StateFlow<Boolean> = _appActionBusy.asStateFlow()

    init {
        usbManager.register()
        loadProfiles()
    }

    override fun onCleared() {
        usbManager.unregister()
        super.onCleared()
    }

    fun clearBanner() {
        _statusBanner.value = null
    }

    fun dismissTextModal() {
        _textModal.value = null
    }

    fun dismissSlotDialog() {
        _slotDialogText.value = null
    }

    fun refreshUsb() {
        usbManager.refreshDevice()
    }

    fun enableOtgWithRoot() {
        viewModelScope.launch {
            val res = OtgHelper.enableOtgViaRoot(getApplication())
            usbManager.refreshDevice()
            res.onSuccess {
                _statusBanner.value = "已通过 Root 开启系统 OTG 开关（若仍未识别请重新插拔一次 OTG 数据线）"
            }.onFailure { err ->
                _statusBanner.value = "开启 OTG 失败: ${err.message}"
            }
        }
    }

    fun requestUsbPermission() {
        viewModelScope.launch {
            val ok = usbManager.requestPermissionForCurrent()
            _statusBanner.value = if (ok) "USB 访问权限已授予" else "未能获取 USB 访问权限"
        }
    }

    fun loadProfiles() {
        viewModelScope.launch(Dispatchers.IO) {
            profileManager.listProfiles().onSuccess { list ->
                _profiles.value = list
            }.onFailure { err ->
                _statusBanner.value = "加载 Profile 失败: ${err.message}"
            }
        }
    }

    fun selectProfile(id: String?) {
        _selectedProfileId.value = id
    }

    fun importProfileZip(uri: Uri) {
        viewModelScope.launch(Dispatchers.IO) {
            val res = profileManager.importProfileZip(uri)
            res.onSuccess { id ->
                loadProfiles()
                _selectedProfileId.value = id
                _statusBanner.value = "已导入自定义 Profile: $id"
            }.onFailure { err ->
                _statusBanner.value = "导入 Profile 失败: ${err.message}"
            }
        }
    }

    private fun appendBootLog(line: String) {
        _bootLogs.value = (_bootLogs.value + line).takeLast(300)
    }

    fun clearBootLogs() {
        _bootLogs.value = emptyList()
    }

    fun startBoot() {
        if (_bootBusy.value) return
        _bootBusy.value = true
        _bootProgress.value = 0
        val app = getApplication<Application>()
        val targetProfile = _selectedProfileId.value
        appendBootLog("[开始] 启动内存救援流程 (Profile: ${targetProfile ?: "自动智能探测"})")
        RescueForegroundService.update(app, "RK Rescue 引导中", "正在扫描设备...", 5, false)

        viewModelScope.launch {
            val result = withContext(Dispatchers.IO) {
                profileManager.ensureBundledProfilesExtracted()
                usbManager.bootToRescue(
                    profilesDir = profileManager.profilesDir.absolutePath,
                    explicitProfileId = targetProfile,
                ) { pct, msg ->
                    _bootProgress.value = pct
                    appendBootLog("[%3d%%] %s".format(pct, msg))
                    RescueForegroundService.update(app, "RK Rescue 引导中", msg, pct, false)
                }
            }
            result.onSuccess { label ->
                _bootProgress.value = 100
                appendBootLog("[完成] 内存救援环境已启动: $label")
                _statusBanner.value = "内存救援已就绪 ($label)"
            }.onFailure { err ->
                appendBootLog("[错误] ${err.message}")
                _statusBanner.value = "引导失败: ${err.message}"
            }
            RescueForegroundService.stop(app)
            _bootBusy.value = false
        }
    }

    fun fetchSlotInfo() {
        viewModelScope.launch {
            val res = usbManager.withOpenedDevice(usbManager.adbMutex, true) { conn, raw, _ ->
                NativeBridge.parseStringData(
                    NativeBridge.nativeAdbShell(conn.fileDescriptor, raw, "rescue-ctl slot-info")
                )
            }
            res.onSuccess { info ->
                _slotDialogText.value = info.trim().ifEmpty { "(无输出)" }
            }.onFailure { err ->
                _statusBanner.value = "读取槽位失败: ${err.message}"
            }
        }
    }

    fun switchSlot(target: String) {
        viewModelScope.launch {
            val res = usbManager.withOpenedDevice(usbManager.adbMutex, true) { conn, raw, _ ->
                NativeBridge.parseStringData(
                    NativeBridge.nativeAdbShell(conn.fileDescriptor, raw, "rescue-ctl switch-slot $target")
                )
            }
            res.onSuccess { info ->
                _slotDialogText.value = null
                appendBootLog("[槽位切换 -> $target] ${info.trim()}")
                _statusBanner.value = "已切换到槽位 $target"
            }.onFailure { err ->
                _statusBanner.value = "切换槽位失败: ${err.message}"
            }
        }
    }

    fun remountAll(mode: String) {
        viewModelScope.launch {
            val res = usbManager.withOpenedDevice(usbManager.adbMutex, true) { conn, raw, _ ->
                NativeBridge.parseStringData(
                    NativeBridge.nativeAdbShell(conn.fileDescriptor, raw, "rescue-ctl remount $mode all")
                )
            }
            res.onSuccess { out ->
                appendBootLog("[重挂载 $mode] ${out.trim()}")
                _statusBanner.value = "已执行 remount $mode all"
            }.onFailure { err ->
                _statusBanner.value = "重挂载失败: ${err.message}"
            }
        }
    }

    fun rebootRescue(mode: String) {
        viewModelScope.launch {
            val res = usbManager.withOpenedDevice(usbManager.adbMutex, true) { conn, raw, _ ->
                NativeBridge.unwrap(
                    NativeBridge.nativeAdbReboot(conn.fileDescriptor, raw, mode)
                ) { true }
            }
            res.onSuccess {
                appendBootLog("[重启] 已发送安全重启指令: $mode")
                _statusBanner.value = "已发送重启指令 ($mode)"
            }.onFailure { err ->
                _statusBanner.value = "重启失败: ${err.message}"
            }
        }
    }

    // ---- Backup & Logs (Storage 2) ----

    fun refreshBackupList() {
        if (_backupLoading.value) return
        _backupLoading.value = true
        viewModelScope.launch {
            val res = usbManager.withOpenedDevice<Triple<List<MtpEntryItem>, List<MtpEntryItem>, List<MtpEntryItem>>>(usbManager.mtpMutex, true) { conn, raw, _ ->
                val fd = conn.fileDescriptor
                val rootRes = NativeBridge.parseEntries(
                    NativeBridge.nativeMtpListChildren(fd, raw, NativeBridge.STORAGE_BACKUP_ID, NativeBridge.ROOT_PARENT_HANDLE)
                )
                if (rootRes.isFailure) {
                    return@withOpenedDevice Result.failure(rootRes.exceptionOrNull()!!)
                }
                val rootEntries = rootRes.getOrThrow()

                val wholeImages = mutableListOf<MtpEntryItem>()
                val logs = mutableListOf<MtpEntryItem>()
                val partImages = mutableListOf<MtpEntryItem>()

                for (item in rootEntries) {
                    if (!item.isDir) {
                        if (item.name.endsWith(".img")) {
                            wholeImages.add(item)
                        } else {
                            logs.add(item)
                        }
                    } else if (item.name == "00_Device_Logs") {
                        val kids = NativeBridge.parseEntries(
                            NativeBridge.nativeMtpListChildren(fd, raw, NativeBridge.STORAGE_BACKUP_ID, item.handle)
                        ).getOrDefault(emptyList())
                        kids.filter { !it.isDir }.forEach { k ->
                            logs.add(k.copy(fullPath = "00_Device_Logs/${k.name}"))
                        }
                    } else if (item.name == "Partitions") {
                        val kids = NativeBridge.parseEntries(
                            NativeBridge.nativeMtpListChildren(fd, raw, NativeBridge.STORAGE_BACKUP_ID, item.handle)
                        ).getOrDefault(emptyList())
                        kids.filter { !it.isDir }.forEach { k ->
                            partImages.add(k.copy(fullPath = "Partitions/${k.name}"))
                        }
                    }
                }
                Result.success(Triple(logs, wholeImages, partImages))
            }
            res.onSuccess { (logs, whole, parts) ->
                _backupLogs.value = logs
                _backupWholeImages.value = whole
                _backupPartImages.value = parts
            }.onFailure { err ->
                _statusBanner.value = "读取备份列表失败: ${err.message}"
            }
            _backupLoading.value = false
        }
    }

    fun cancelTransfer() {
        NativeBridge.nativeCancelTransfer()
    }

    fun pullSingleToUri(entry: MtpEntryItem, destUri: Uri) {
        val app = getApplication<Application>()
        viewModelScope.launch {
            val res = pullEntryInternal(entry, destUri, app)
            res.onSuccess { (bytes, sha) ->
                _lastChecksum.value = entry.name to sha
                _statusBanner.value = "导出完成: ${entry.name} (${formatByteSize(bytes)})"
            }.onFailure { err ->
                _statusBanner.value = "导出失败: ${err.message}"
            }
            _transferState.value = null
            RescueForegroundService.stop(app)
        }
    }

    fun pullBatchToTree(entries: List<MtpEntryItem>, treeUri: Uri) {
        if (entries.isEmpty()) return
        val app = getApplication<Application>()
        viewModelScope.launch {
            val docId = DocumentsContract.getTreeDocumentId(treeUri)
            val parentDocUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, docId)
            var okCount = 0
            for (entry in entries) {
                val createdUri = withContext(Dispatchers.IO) {
                    DocumentsContract.createDocument(
                        app.contentResolver,
                        parentDocUri,
                        "application/octet-stream",
                        entry.name,
                    )
                }
                if (createdUri == null) {
                    _statusBanner.value = "无法在目标目录创建文件: ${entry.name}"
                    break
                }
                val res = pullEntryInternal(entry, createdUri, app)
                if (res.isSuccess) {
                    okCount++
                    _lastChecksum.value = entry.name to res.getOrThrow().second
                } else {
                    _statusBanner.value = "批量导出中止于 ${entry.name}: ${res.exceptionOrNull()?.message}"
                    break
                }
            }
            if (okCount == entries.size) {
                _statusBanner.value = "批量导出完成 ($okCount/${entries.size} 个镜像)"
            }
            _transferState.value = null
            RescueForegroundService.stop(app)
        }
    }

    private suspend fun pullEntryInternal(
        entry: MtpEntryItem,
        destUri: Uri,
        app: Application,
    ): Result<Pair<Long, String>> {
        val startMs = System.currentTimeMillis()
        _transferState.value = TransferProgressState(entry.name, 0, entry.size, 0)
        RescueForegroundService.update(app, "备份: ${entry.name}", "准备传输...", 0, true)
        return usbManager.withOpenedDevice(usbManager.mtpMutex, true) { conn, raw, _ ->
            val pfd = app.contentResolver.openFileDescriptor(destUri, "w")
                ?: return@withOpenedDevice Result.failure(Exception("无法打开目标文件进行写入"))
            val outFd = pfd.detachFd()
            var lastUiUpdate = 0L
            val cb = object : TransferProgressCallback {
                override fun onProgress(transferred: Long, total: Long) {
                    val now = System.currentTimeMillis()
                    if (now - lastUiUpdate < 120L && transferred < total) return
                    lastUiUpdate = now
                    val elapsedSec = ((now - startMs).coerceAtLeast(1L)) / 1000.0
                    val speed = (transferred / elapsedSec).toLong()
                    _transferState.value = TransferProgressState(entry.name, transferred, total, speed)
                    val pct = if (total > 0) ((transferred * 100) / total).toInt().coerceIn(0, 100) else -1
                    RescueForegroundService.update(
                        app,
                        "备份: ${entry.name}",
                        "${formatByteSize(transferred)} / ${formatByteSize(total)} (${formatByteSize(speed)}/s)",
                        pct,
                        true,
                    )
                }
            }
            // outFd ownership passes to Rust File::from_raw_fd
            NativeBridge.parsePullResult(
                NativeBridge.nativeMtpPullToFd(
                    conn.fileDescriptor,
                    raw,
                    entry.handle,
                    entry.size,
                    outFd,
                    cb,
                )
            ).map { it.bytes to it.sha256 }
        }
    }

    // ---- Explorer (Storage 1) ----

    fun refreshExplorer() {
        val cur = _breadcrumbs.value.last()
        loadExplorerDir(cur.parentHandle)
    }

    fun enterExplorerDir(entry: MtpEntryItem) {
        if (!entry.isDir) return
        _breadcrumbs.value = _breadcrumbs.value + BreadcrumbNode(entry.name, entry.handle)
        loadExplorerDir(entry.handle)
    }

    fun navigateBreadcrumb(index: Int) {
        val list = _breadcrumbs.value
        if (index !in list.indices) return
        val trimmed = list.take(index + 1)
        _breadcrumbs.value = trimmed
        loadExplorerDir(trimmed.last().parentHandle)
    }

    fun navigateUpExplorer(): Boolean {
        val list = _breadcrumbs.value
        if (list.size <= 1) return false
        navigateBreadcrumb(list.lastIndex - 1)
        return true
    }

    private fun loadExplorerDir(parentHandle: Long) {
        if (_explorerLoading.value) return
        _explorerLoading.value = true
        viewModelScope.launch {
            val res = usbManager.withOpenedDevice(usbManager.mtpMutex, true) { conn, raw, _ ->
                NativeBridge.parseEntries(
                    NativeBridge.nativeMtpListChildren(
                        conn.fileDescriptor,
                        raw,
                        NativeBridge.STORAGE_PARTS_ID,
                        parentHandle,
                    )
                )
            }
            res.onSuccess { list ->
                _explorerEntries.value = list.sortedWith(compareBy<MtpEntryItem> { !it.isDir }.thenBy { it.name })
            }.onFailure { err ->
                _statusBanner.value = "读取目录失败: ${err.message}"
            }
            _explorerLoading.value = false
        }
    }

    fun openTextPreview(entry: MtpEntryItem, editable: Boolean) {
        val maxBytes = 512L * 1024L
        if (entry.size > maxBytes) {
            _statusBanner.value = "文件超过 512 KiB，请使用“导出到手机”查看"
            return
        }
        viewModelScope.launch {
            val res = usbManager.withOpenedDevice(usbManager.mtpMutex, true) { conn, raw, _ ->
                NativeBridge.parseStringData(
                    NativeBridge.nativeMtpReadText(conn.fileDescriptor, raw, entry.handle, maxBytes)
                )
            }
            res.onSuccess { text ->
                _textModal.value = TextModalState(
                    title = entry.name,
                    content = text,
                    editable = editable && !entry.readOnly,
                    storageId = entry.storageId,
                    parentHandle = entry.parent,
                    fileName = entry.name,
                )
            }.onFailure { err ->
                _statusBanner.value = "读取文本失败: ${err.message}"
            }
        }
    }

    fun saveTextModal(newContent: String) {
        val modal = _textModal.value ?: return
        if (!modal.editable) return
        viewModelScope.launch {
            val res = usbManager.withOpenedDevice(usbManager.mtpMutex, true) { conn, raw, _ ->
                NativeBridge.parseHandle(
                    NativeBridge.nativeMtpWriteText(
                        conn.fileDescriptor,
                        raw,
                        modal.storageId,
                        modal.parentHandle,
                        modal.fileName,
                        newContent,
                    )
                )
            }
            res.onSuccess {
                _textModal.value = null
                _statusBanner.value = "已保存: ${modal.fileName}"
                refreshExplorer()
            }.onFailure { err ->
                _statusBanner.value = "保存失败: ${err.message}"
            }
        }
    }

    fun createDirectory(name: String) {
        val trimmed = name.trim()
        if (trimmed.isEmpty()) return
        val curParent = _breadcrumbs.value.last().parentHandle
        if (curParent == NativeBridge.ROOT_PARENT_HANDLE) {
            _statusBanner.value = "请先进入某个可写分区目录"
            return
        }
        viewModelScope.launch {
            val res = usbManager.withOpenedDevice(usbManager.mtpMutex, true) { conn, raw, _ ->
                NativeBridge.parseHandle(
                    NativeBridge.nativeMtpMkdir(
                        conn.fileDescriptor,
                        raw,
                        NativeBridge.STORAGE_PARTS_ID,
                        curParent,
                        trimmed,
                    )
                )
            }
            res.onSuccess {
                _statusBanner.value = "已创建文件夹: $trimmed"
                refreshExplorer()
            }.onFailure { err ->
                _statusBanner.value = "创建失败: ${err.message}"
            }
        }
    }

    fun renameEntry(entry: MtpEntryItem, newName: String) {
        val trimmed = newName.trim()
        if (trimmed.isEmpty() || trimmed == entry.name) return
        viewModelScope.launch {
            val res = usbManager.withOpenedDevice(usbManager.mtpMutex, true) { conn, raw, _ ->
                NativeBridge.unwrap(
                    NativeBridge.nativeMtpRename(conn.fileDescriptor, raw, entry.handle, trimmed)
                ) { true }
            }
            res.onSuccess {
                _statusBanner.value = "已重命名为: $trimmed"
                refreshExplorer()
            }.onFailure { err ->
                _statusBanner.value = "重命名失败: ${err.message}"
            }
        }
    }

    fun deleteEntry(entry: MtpEntryItem) {
        viewModelScope.launch {
            val res = usbManager.withOpenedDevice(usbManager.mtpMutex, true) { conn, raw, _ ->
                NativeBridge.unwrap(
                    NativeBridge.nativeMtpDelete(conn.fileDescriptor, raw, entry.handle)
                ) { true }
            }
            res.onSuccess {
                _statusBanner.value = "已删除: ${entry.name}"
                refreshExplorer()
            }.onFailure { err ->
                _statusBanner.value = "删除失败: ${err.message}"
            }
        }
    }

    fun uploadFileFromUri(uri: Uri) {
        val curParent = _breadcrumbs.value.last().parentHandle
        if (curParent == NativeBridge.ROOT_PARENT_HANDLE) {
            _statusBanner.value = "请先进入某个可写分区目录再上传"
            return
        }
        val app = getApplication<Application>()
        viewModelScope.launch {
            val (displayName, size) = withContext(Dispatchers.IO) {
                var name = "upload.bin"
                var fileSize = -1L
                app.contentResolver.query(uri, null, null, null, null)?.use { cursor ->
                    if (cursor.moveToFirst()) {
                        val nIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                        val sIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                        if (nIdx >= 0) cursor.getString(nIdx)?.let { name = it }
                        if (sIdx >= 0 && !cursor.isNull(sIdx)) fileSize = cursor.getLong(sIdx)
                    }
                }
                if (fileSize < 0) {
                    app.contentResolver.openAssetFileDescriptor(uri, "r")?.use { afd ->
                        if (afd.length >= 0) fileSize = afd.length
                    }
                }
                name to fileSize.coerceAtLeast(0L)
            }
            val startMs = System.currentTimeMillis()
            _transferState.value = TransferProgressState("上传 $displayName", 0, size, 0)
            RescueForegroundService.update(app, "上传: $displayName", "正在写入分区...", 0, true)

            val res = usbManager.withOpenedDevice(usbManager.mtpMutex, true) { conn, raw, _ ->
                val pfd = app.contentResolver.openFileDescriptor(uri, "r")
                    ?: return@withOpenedDevice Result.failure(Exception("无法打开所选文件"))
                val inFd = pfd.detachFd()
                var lastUi = 0L
                val cb = object : TransferProgressCallback {
                    override fun onProgress(transferred: Long, total: Long) {
                        val now = System.currentTimeMillis()
                        if (now - lastUi < 120L && transferred < total) return
                        lastUi = now
                        val elapsedSec = ((now - startMs).coerceAtLeast(1L)) / 1000.0
                        val speed = (transferred / elapsedSec).toLong()
                        _transferState.value = TransferProgressState("上传 $displayName", transferred, total, speed)
                    }
                }
                NativeBridge.parseHandle(
                    NativeBridge.nativeMtpUploadFromFd(
                        conn.fileDescriptor,
                        raw,
                        NativeBridge.STORAGE_PARTS_ID,
                        curParent,
                        displayName,
                        size,
                        inFd,
                        cb,
                    )
                )
            }
            _transferState.value = null
            RescueForegroundService.stop(app)
            res.onSuccess {
                _statusBanner.value = "上传成功: $displayName"
                refreshExplorer()
            }.onFailure { err ->
                _statusBanner.value = "上传失败: ${err.message}"
            }
        }
    }

    // ---- Root Terminal ----

    fun runTerminalCommand(rawCommand: String) {
        val cmd = rawCommand.trim()
        if (cmd.isEmpty() || _terminalBusy.value) return
        if (cmd == "clear") {
            _terminalHistory.value = emptyList()
            return
        }
        val cwdBefore = _terminalCwd.value
        val prompt = "[rescue:$cwdBefore]#"
        _terminalBusy.value = true
        val escapedCwd = cwdBefore.replace("'", "'\\''")
        val wrapped = "cd '$escapedCwd' 2>/dev/null || cd /; $cmd; printf '\\n__RK_CWD__:%s\\n' \"$(pwd)\""

        viewModelScope.launch {
            val res = usbManager.withOpenedDevice(usbManager.adbMutex, true) { conn, raw, _ ->
                NativeBridge.parseStringData(
                    NativeBridge.nativeAdbShell(conn.fileDescriptor, raw, wrapped)
                )
            }
            res.onSuccess { resp ->
                val marker = "__RK_CWD__:"
                val idx = resp.lastIndexOf(marker)
                val cleanBody = if (idx >= 0) {
                    val newCwd = resp.substring(idx + marker.length).trim()
                    if (newCwd.isNotEmpty()) _terminalCwd.value = newCwd
                    resp.substring(0, idx).trimEnd('\r', '\n')
                } else {
                    resp.trimEnd('\r', '\n')
                }
                _terminalHistory.value = (_terminalHistory.value + TerminalLine(prompt, cmd, cleanBody)).takeLast(120)
            }.onFailure { err ->
                _terminalHistory.value = (_terminalHistory.value + TerminalLine(
                    prompt,
                    cmd,
                    "错误: ${err.message}",
                    isError = true,
                )).takeLast(120)
            }
            _terminalBusy.value = false
        }
    }

    fun clearTerminal() {
        _terminalHistory.value = emptyList()
    }

    // ---- App Manager (Offline miniapp_cli over Rescue ADB + MTP) ----

    private fun shQuote(s: String): String = "'${s.replace("'", "'\\''")}'"

    fun refreshInstalledApps() {
        if (_appsLoading.value) return
        _appsLoading.value = true
        viewModelScope.launch {
            val res = usbManager.withOpenedDevice<InstalledAppsState>(usbManager.adbMutex, true) { conn, raw, _ ->
                val rawOut = NativeBridge.parseStringData(
                    NativeBridge.nativeAdbShell(conn.fileDescriptor, raw, "miniapp_cli list --include-icons --json")
                ).getOrElse { return@withOpenedDevice Result.failure(it) }
                NativeBridge.parseInstalledAppsResponse(rawOut)
            }
            res.onSuccess { state ->
                _installedAppsState.value = state
            }.onFailure { err ->
                _statusBanner.value = "读取笔上应用列表失败: ${err.message}"
            }
            _appsLoading.value = false
        }
    }

    fun inspectSelectedAmrs(uris: List<Uri>) {
        if (uris.isEmpty()) return
        val app = getApplication<Application>()
        viewModelScope.launch {
            val existingMap = _installedAppsState.value?.apps?.associateBy { it.appid }.orEmpty()
            val previews = withContext(Dispatchers.IO) {
                uris.map { uri ->
                    var displayName = "package.amr"
                    var fileSize = -1L
                    app.contentResolver.query(uri, null, null, null, null)?.use { cursor ->
                        if (cursor.moveToFirst()) {
                            val nIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                            val sIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                            if (nIdx >= 0) cursor.getString(nIdx)?.let { displayName = it }
                            if (sIdx >= 0 && !cursor.isNull(sIdx)) fileSize = cursor.getLong(sIdx)
                        }
                    }
                    if (fileSize < 0) {
                        app.contentResolver.openAssetFileDescriptor(uri, "r")?.use { afd ->
                            if (afd.length >= 0) fileSize = afd.length
                        }
                    }
                    val parsed = try {
                        val pfd = app.contentResolver.openFileDescriptor(uri, "r")
                        if (pfd == null) {
                            Result.failure(Exception("无法打开文件"))
                        } else {
                            // Seekable copy if content provider returns non-seekable pipe
                            val rawFd = pfd.detachFd()
                            NativeBridge.parseAmrPreview(
                                NativeBridge.nativeInspectLocalAmr(rawFd, fileSize.coerceAtLeast(0L)),
                                uri.toString(),
                                displayName,
                            )
                        }
                    } catch (t: Throwable) {
                        Result.failure(t)
                    }
                    parsed.map { p ->
                        p.copy(existingVersion = existingMap[p.appid]?.version)
                    }.getOrElse { err ->
                        AmrPackagePreview(
                            uriString = uri.toString(),
                            displayName = displayName,
                            appid = "",
                            appName = displayName,
                            version = "-",
                            category = "",
                            fileSize = fileSize.coerceAtLeast(0L),
                            iconBase64 = null,
                            detectedAbis = emptyList(),
                            libSubdirs = emptyList(),
                            certFileCount = 0,
                            blacklisted = false,
                            blacklistReason = null,
                            coreProtected = false,
                            coreProtectedReason = null,
                            selectedForInstall = false,
                            error = err.message ?: "解析失败",
                        )
                    }
                }
            }
            _amrPreviews.value = previews
        }
    }

    fun toggleAmrPreviewSelection(uriString: String) {
        val list = _amrPreviews.value ?: return
        _amrPreviews.value = list.map { p ->
            if (p.uriString == uriString && !p.blacklisted && !p.coreProtected && p.error == null) {
                p.copy(selectedForInstall = !p.selectedForInstall)
            } else {
                p
            }
        }
    }

    fun dismissInstallPreview() {
        _amrPreviews.value = null
    }

    fun confirmInstallAmrs() {
        val targets = _amrPreviews.value
            ?.filter { it.selectedForInstall && !it.blacklisted && !it.coreProtected && it.error == null }
            .orEmpty()
        if (targets.isEmpty() || _appActionBusy.value) return
        _amrPreviews.value = null
        _appActionBusy.value = true
        val app = getApplication<Application>()

        viewModelScope.launch {
            var okCount = 0
            val errors = mutableListOf<String>()
            for (pkg in targets) {
                val uri = Uri.parse(pkg.uriString)
                val safeFileName = pkg.displayName.ifBlank { "${pkg.appid}.amr" }
                    .replace(Regex("[^A-Za-z0-9._-]"), "_")
                val startMs = System.currentTimeMillis()
                _transferState.value = TransferProgressState("上传 ${pkg.appName}", 0, pkg.fileSize, 0)
                RescueForegroundService.update(app, "安装 ${pkg.appName}", "正在上传安装包...", 0, true)

                val doMtpUpload: suspend () -> Result<String> = {
                    usbManager.withOpenedDevice<String>(usbManager.mtpMutex, true) { conn, raw, _ ->
                        val fd = conn.fileDescriptor
                        val roots = NativeBridge.parseEntries(
                            NativeBridge.nativeMtpListChildren(fd, raw, NativeBridge.STORAGE_PARTS_ID, NativeBridge.ROOT_PARENT_HANDLE)
                        ).getOrElse { return@withOpenedDevice Result.failure(it) }

                        val part = roots.firstOrNull { it.isDir && it.name == "userdisk" && !it.readOnly }
                            ?: roots.firstOrNull { it.isDir && it.name == "userdata" && !it.readOnly }
                            ?: return@withOpenedDevice Result.failure(Exception("NO_WRITABLE_PART"))

                        val children = NativeBridge.parseEntries(
                            NativeBridge.nativeMtpListChildren(fd, raw, NativeBridge.STORAGE_PARTS_ID, part.handle)
                        ).getOrDefault(emptyList())
                        val tmpName = ".pentoolbox_tmp"
                        val tmpHandle = children.firstOrNull { it.isDir && it.name == tmpName }?.handle
                            ?: NativeBridge.parseHandle(
                                NativeBridge.nativeMtpMkdir(fd, raw, NativeBridge.STORAGE_PARTS_ID, part.handle, tmpName)
                            ).getOrElse { return@withOpenedDevice Result.failure(it) }

                        val pfd = app.contentResolver.openFileDescriptor(uri, "r")
                            ?: return@withOpenedDevice Result.failure(Exception("无法读取所选 AMR 文件"))
                        val inFd = pfd.detachFd()
                        var lastUi = 0L
                        val cb = object : TransferProgressCallback {
                            override fun onProgress(transferred: Long, total: Long) {
                                val now = System.currentTimeMillis()
                                if (now - lastUi < 120L && transferred < total) return
                                lastUi = now
                                val elapsedSec = ((now - startMs).coerceAtLeast(1L)) / 1000.0
                                val speed = (transferred / elapsedSec).toLong()
                                _transferState.value = TransferProgressState("上传 ${pkg.appName}", transferred, total, speed)
                            }
                        }
                        NativeBridge.parseHandle(
                            NativeBridge.nativeMtpUploadFromFd(
                                fd,
                                raw,
                                NativeBridge.STORAGE_PARTS_ID,
                                tmpHandle,
                                safeFileName,
                                pkg.fileSize,
                                inFd,
                                cb,
                            )
                        ).map { "/mnt/rescue_root/${part.name}/$tmpName/$safeFileName" }
                    }
                }

                var uploadRes = doMtpUpload()
                if (uploadRes.exceptionOrNull()?.message == "NO_WRITABLE_PART") {
                    usbManager.withOpenedDevice(usbManager.adbMutex, true) { adbConn, adbRaw, _ ->
                        NativeBridge.parseStringData(
                            NativeBridge.nativeAdbShell(adbConn.fileDescriptor, adbRaw, "rescue-ctl remount rw all")
                        )
                    }
                    uploadRes = doMtpUpload().let { retry ->
                        if (retry.exceptionOrNull()?.message == "NO_WRITABLE_PART") {
                            Result.failure(Exception("未找到可写的 userdisk / userdata 分区"))
                        } else {
                            retry
                        }
                    }
                }

                if (uploadRes.isFailure) {
                    errors.add("${pkg.appName}: 上传失败 (${uploadRes.exceptionOrNull()?.message})")
                    continue
                }

                val remotePath = uploadRes.getOrThrow()
                _transferState.value = TransferProgressState("正在离线安装 ${pkg.appName}...", pkg.fileSize, pkg.fileSize, 0)
                RescueForegroundService.update(app, "安装 ${pkg.appName}", "正在校验并写入系统注册表...", 100, true)

                val instRes = usbManager.withOpenedDevice(usbManager.adbMutex, true) { conn, raw, _ ->
                    val q = shQuote(remotePath)
                    val shell = "miniapp_cli install --json $q; rc=\$?; rm -f $q; exit \$rc"
                    NativeBridge.parseStringData(
                        NativeBridge.nativeAdbShell(conn.fileDescriptor, raw, shell)
                    )
                }

                instRes.onSuccess { out ->
                    try {
                        val obj = JSONObject(out.trim())
                        if (obj.optInt("ret", -1) == 0) {
                            okCount++
                        } else {
                            errors.add("${pkg.appName}: ${obj.optString("message", "安装失败")}")
                        }
                    } catch (_: Throwable) {
                        errors.add("${pkg.appName}: ${out.trim().ifEmpty { "安装响应异常" }}")
                    }
                }.onFailure { err ->
                    errors.add("${pkg.appName}: ${err.message}")
                }
            }

            _transferState.value = null
            RescueForegroundService.stop(app)
            _appActionBusy.value = false

            _statusBanner.value = if (errors.isEmpty()) {
                "已完成安装 $okCount/${targets.size} 个应用，安全重启回原系统后生效"
            } else {
                "安装完成 $okCount/${targets.size}，失败: ${errors.joinToString("；")}"
            }
            refreshInstalledApps()
        }
    }

    fun uninstallPenApp(appItem: InstalledPenApp, purgeData: Boolean) {
        if (_appActionBusy.value) return
        _appActionBusy.value = true
        viewModelScope.launch {
            val res = usbManager.withOpenedDevice(usbManager.adbMutex, true) { conn, raw, _ ->
                val flag = if (purgeData) " --purge-data" else ""
                NativeBridge.parseStringData(
                    NativeBridge.nativeAdbShell(
                        conn.fileDescriptor,
                        raw,
                        "miniapp_cli uninstall --json$flag ${shQuote(appItem.appid)}",
                    )
                )
            }
            res.onSuccess { out ->
                try {
                    val obj = JSONObject(out.trim())
                    if (obj.optInt("ret", -1) == 0) {
                        _statusBanner.value = obj.optString("message", "已卸载 ${appItem.name}")
                    } else {
                        _statusBanner.value = "卸载被拒绝: ${obj.optString("message", "未知错误")}"
                    }
                } catch (_: Throwable) {
                    _statusBanner.value = "卸载结果: ${out.trim()}"
                }
            }.onFailure { err ->
                _statusBanner.value = "卸载失败: ${err.message}"
            }
            _appActionBusy.value = false
            refreshInstalledApps()
        }
    }

    fun toggleAppDesktop(appItem: InstalledPenApp, show: Boolean) {
        viewModelScope.launch {
            val res = usbManager.withOpenedDevice(usbManager.adbMutex, true) { conn, raw, _ ->
                val mode = if (show) "on" else "off"
                NativeBridge.parseStringData(
                    NativeBridge.nativeAdbShell(
                        conn.fileDescriptor,
                        raw,
                        "miniapp_cli set-desktop --json ${shQuote(appItem.appid)} $mode",
                    )
                )
            }
            res.onSuccess { out ->
                try {
                    val obj = JSONObject(out.trim())
                    if (obj.optInt("ret", -1) == 0) {
                        _installedAppsState.value = _installedAppsState.value?.let { st ->
                            st.copy(apps = st.apps.map {
                                if (it.appid == appItem.appid) it.copy(showOnDesktop = show) else it
                            })
                        }
                        _statusBanner.value = "${appItem.name} 已${if (show) "显示在" else "隐藏于"}桌面"
                    } else {
                        _statusBanner.value = obj.optString("message", "修改桌面显示失败")
                    }
                } catch (_: Throwable) {
                    _statusBanner.value = "修改桌面显示失败"
                }
            }.onFailure { err ->
                _statusBanner.value = "修改失败: ${err.message}"
            }
        }
    }

    fun openBundledLegalDoc(assetName: String, title: String) {
        viewModelScope.launch {
            val content = withContext(Dispatchers.IO) {
                runCatching {
                    getApplication<Application>().assets.open(assetName)
                        .bufferedReader(Charsets.UTF_8)
                        .use { it.readText() }
                }.getOrElse {
                    "未能读取内置文档 ($assetName)，请访问仓库查看完整声明：\nhttps://github.com/CodingXiaoheng/YoudaoPenToolbox"
                }
            }
            _textModal.value = TextModalState(
                title = title,
                content = content,
                editable = false,
            )
        }
    }
}
