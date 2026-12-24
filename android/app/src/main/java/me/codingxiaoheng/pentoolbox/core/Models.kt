package me.codingxiaoheng.pentoolbox.core

enum class UsbDeviceMode(val label: String) {
    StockAdb("正常系统 ADB"),
    Loader("Rockusb Loader"),
    Maskrom("BootROM Maskrom"),
    Fastboot("RAM Fastboot"),
    RescueMtpAdb("内存救援已就绪 (MTP + Root ADB)");

    companion object {
        fun fromWire(value: String): UsbDeviceMode = when (value) {
            "StockAdb" -> StockAdb
            "Loader" -> Loader
            "Maskrom" -> Maskrom
            "Fastboot" -> Fastboot
            "RescueMtpAdb" -> RescueMtpAdb
            else -> StockAdb
        }
    }
}

data class ProfileItem(
    val id: String,
    val displayName: String,
    val soc: String,
    val extends: String?,
    val maskromPids: List<String>,
    val notes: String?,
)

data class DetectedUsbDevice(
    val deviceName: String,
    val vid: Int,
    val pid: Int,
    val bcdUsb: Int,
    val mode: UsbDeviceMode,
    val product: String?,
    val serial: String?,
    val hasPermission: Boolean,
) {
    val vidPidHex: String
        get() = "%04x:%04x".format(vid and 0xFFFF, pid and 0xFFFF)

    val bcdUsbHex: String
        get() = if (bcdUsb == 0) "待授权" else "0x%04x".format(bcdUsb and 0xFFFF)
}

data class MtpStorageItem(
    val storageId: Long,
    val description: String,
    val maxCapacity: Long,
    val freeSpace: Long,
)

data class MtpEntryItem(
    val handle: Long,
    val storageId: Long,
    val parent: Long,
    val isDir: Boolean,
    val readOnly: Boolean,
    val name: String,
    val fullPath: String,
    val size: Long,
)

data class PullResult(
    val bytes: Long,
    val sha256: String,
)

data class TransferProgressState(
    val title: String,
    val transferred: Long,
    val total: Long,
    val speedBytesPerSec: Long,
) {
    val fraction: Float
        get() = if (total > 0) (transferred.toFloat() / total.toFloat()).coerceIn(0f, 1f) else 0f
}

data class BreadcrumbNode(
    val label: String,
    val parentHandle: Long,
)

data class InstalledPenApp(
    val appid: String,
    val name: String,
    val version: String,
    val category: String,
    val flag: Long,
    val isSystem: Boolean,
    val canUninstall: Boolean,
    val canToggleDesktop: Boolean,
    val showOnDesktop: Boolean,
    val isBlacklisted: Boolean,
    val activeSlot: String,
    val installPath: String,
    val packageDir: String,
    val iconBase64: String?,
)

data class InstalledAppsState(
    val deviceModel: String,
    val platformId: String,
    val isTwoTier: Boolean,
    val registryPath: String,
    val installRoot: String,
    val apps: List<InstalledPenApp>,
)

data class AmrPackagePreview(
    val uriString: String,
    val displayName: String,
    val appid: String,
    val appName: String,
    val version: String,
    val category: String,
    val fileSize: Long,
    val iconBase64: String?,
    val detectedAbis: List<String>,
    val libSubdirs: List<String>,
    val certFileCount: Int,
    val blacklisted: Boolean,
    val blacklistReason: String?,
    val coreProtected: Boolean,
    val coreProtectedReason: String?,
    val existingVersion: String? = null,
    val selectedForInstall: Boolean = true,
    val error: String? = null,
)

data class BlacklistItem(
    val appid: String,
    val name: String,
    val reason: String,
)

fun formatByteSize(bytes: Long): String {
    if (bytes < 0) return "0 B"
    val units = arrayOf("B", "KiB", "MiB", "GiB", "TiB")
    var value = bytes.toDouble()
    var unitIdx = 0
    while (value >= 1024.0 && unitIdx < units.lastIndex) {
        value /= 1024.0
        unitIdx++
    }
    return if (unitIdx == 0) "$bytes B" else "%.2f %s".format(value, units[unitIdx])
}
