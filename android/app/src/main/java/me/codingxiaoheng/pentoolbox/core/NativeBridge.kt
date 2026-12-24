package me.codingxiaoheng.pentoolbox.core

import org.json.JSONArray
import org.json.JSONObject

interface BootProgressCallback {
    fun onProgress(percent: Int, message: String)
}

interface TransferProgressCallback {
    fun onProgress(transferred: Long, total: Long)
}

interface AdbAuthBridge {
    fun signToken(token: ByteArray): ByteArray
    fun getAdbPublicKeyBytes(): ByteArray
}

object NativeBridge {
    init {
        System.loadLibrary("rk_rescue_jni")
    }

    const val ROOT_PARENT_HANDLE: Long = 0xFFFF_FFFFL
    const val STORAGE_PARTS_ID: Long = 0x0001_0001L
    const val STORAGE_BACKUP_ID: Long = 0x0002_0001L

    external fun nativeListProfiles(profilesDir: String): String
    external fun nativeInspectDevice(
        rawDesc: ByteArray,
        manufacturer: String,
        product: String,
        serial: String,
    ): String

    external fun nativeClassifyHint(vid: Int, pid: Int, ifaceTriples: IntArray): String
    external fun nativeStageStockAdbToLoader(
        fd: Int,
        rawDesc: ByteArray,
        manufacturer: String,
        product: String,
        serial: String,
        authBridge: AdbAuthBridge?,
    ): String

    external fun nativeStageLoaderToMaskrom(
        fd: Int,
        rawDesc: ByteArray,
        profilesDir: String,
        explicitProfile: String,
    ): String

    external fun nativeStageMaskromUpload(
        fd: Int,
        rawDesc: ByteArray,
        profilesDir: String,
        profileId: String,
        progressCb: BootProgressCallback?,
    ): String

    external fun nativeStageFastbootBoot(
        fd: Int,
        rawDesc: ByteArray,
        profilesDir: String,
        profileId: String,
        progressCb: BootProgressCallback?,
    ): String

    external fun nativeMtpListStorages(fd: Int, rawDesc: ByteArray): String
    external fun nativeMtpListPath(fd: Int, rawDesc: ByteArray, remotePath: String): String
    external fun nativeMtpListChildren(
        fd: Int,
        rawDesc: ByteArray,
        storageId: Long,
        parentHandle: Long,
    ): String

    external fun nativeMtpPullToFd(
        usbFd: Int,
        rawDesc: ByteArray,
        objectHandle: Long,
        totalSize: Long,
        outDetachedFd: Int,
        progressCb: TransferProgressCallback?,
    ): String

    external fun nativeMtpUploadFromFd(
        usbFd: Int,
        rawDesc: ByteArray,
        storageId: Long,
        parentHandle: Long,
        fileName: String,
        fileSize: Long,
        inDetachedFd: Int,
        progressCb: TransferProgressCallback?,
    ): String

    external fun nativeMtpReadText(
        usbFd: Int,
        rawDesc: ByteArray,
        objectHandle: Long,
        maxBytes: Long,
    ): String

    external fun nativeMtpWriteText(
        usbFd: Int,
        rawDesc: ByteArray,
        storageId: Long,
        parentHandle: Long,
        fileName: String,
        content: String,
    ): String

    external fun nativeMtpMkdir(
        usbFd: Int,
        rawDesc: ByteArray,
        storageId: Long,
        parentHandle: Long,
        dirName: String,
    ): String

    external fun nativeMtpDelete(usbFd: Int, rawDesc: ByteArray, objectHandle: Long): String
    external fun nativeMtpRename(
        usbFd: Int,
        rawDesc: ByteArray,
        objectHandle: Long,
        newName: String,
    ): String

    external fun nativeAdbShell(usbFd: Int, rawDesc: ByteArray, command: String): String
    external fun nativeAdbReboot(usbFd: Int, rawDesc: ByteArray, mode: String): String
    external fun nativeInspectLocalAmr(detachedFd: Int, fileSize: Long): String
    external fun nativeListBlacklist(): String
    external fun nativeCancelTransfer()
    external fun nativeResetCancel()

    fun <T> unwrap(json: String, parse: (JSONObject) -> T): Result<T> {
        return try {
            val root = JSONObject(json)
            if (root.optBoolean("ok", false)) {
                Result.success(parse(root))
            } else {
                Result.failure(Exception(root.optString("error", "Unknown native error")))
            }
        } catch (t: Throwable) {
            Result.failure(Exception("JSON parse error: ${t.message}"))
        }
    }

    fun parseProfiles(json: String): Result<List<ProfileItem>> = unwrap(json) { root ->
        val arr = root.optJSONArray("data") ?: JSONArray()
        buildList {
            for (i in 0 until arr.length()) {
                val o = arr.getJSONObject(i)
                val pidsArr = o.optJSONArray("maskromPids") ?: JSONArray()
                val pids = List(pidsArr.length()) { idx -> pidsArr.optString(idx) }
                add(
                    ProfileItem(
                        id = o.getString("id"),
                        displayName = o.getString("displayName"),
                        soc = o.getString("soc"),
                        extends = o.optString("extends").ifEmpty { null },
                        maskromPids = pids,
                        notes = o.optString("notes").ifEmpty { null },
                    )
                )
            }
        }
    }

    fun parseDeviceInfo(json: String, deviceName: String, hasPermission: Boolean): Result<DetectedUsbDevice> =
        unwrap(json) { root ->
            val d = root.getJSONObject("data")
            DetectedUsbDevice(
                deviceName = deviceName,
                vid = d.getInt("vid"),
                pid = d.getInt("pid"),
                bcdUsb = d.optInt("bcdUsb", 0),
                mode = UsbDeviceMode.fromWire(d.getString("mode")),
                product = if (d.isNull("product")) null else d.optString("product").ifEmpty { null },
                serial = if (d.isNull("serial")) null else d.optString("serial").ifEmpty { null },
                hasPermission = hasPermission,
            )
        }

    fun parseStorages(json: String): Result<List<MtpStorageItem>> = unwrap(json) { root ->
        val arr = root.optJSONArray("data") ?: JSONArray()
        buildList {
            for (i in 0 until arr.length()) {
                val o = arr.getJSONObject(i)
                add(
                    MtpStorageItem(
                        storageId = o.getLong("storageId"),
                        description = o.optString("description"),
                        maxCapacity = o.optLong("maxCapacity"),
                        freeSpace = o.optLong("freeSpace"),
                    )
                )
            }
        }
    }

    fun parseEntries(json: String): Result<List<MtpEntryItem>> = unwrap(json) { root ->
        val arr = root.optJSONArray("data") ?: JSONArray()
        buildList {
            for (i in 0 until arr.length()) {
                val o = arr.getJSONObject(i)
                add(
                    MtpEntryItem(
                        handle = o.getLong("handle"),
                        storageId = o.getLong("storageId"),
                        parent = o.getLong("parent"),
                        isDir = o.optBoolean("isDir", false),
                        readOnly = o.optBoolean("readOnly", false),
                        name = o.optString("name"),
                        fullPath = o.optString("fullPath"),
                        size = o.optLong("size", 0L),
                    )
                )
            }
        }
    }

    fun parsePullResult(json: String): Result<PullResult> = unwrap(json) { root ->
        val d = root.getJSONObject("data")
        PullResult(
            bytes = d.getLong("bytes"),
            sha256 = d.getString("sha256"),
        )
    }

    fun parseStringData(json: String): Result<String> = unwrap(json) { root ->
        root.optString("data", "")
    }

    fun parseHandle(json: String): Result<Long> = unwrap(json) { root ->
        root.getJSONObject("data").optLong("handle", 0L)
    }

    fun parseAmrPreview(json: String, uriString: String, displayName: String): Result<AmrPackagePreview> =
        unwrap(json) { root ->
            val d = root.getJSONObject("data")
            val abisArr = d.optJSONArray("detectedAbis") ?: JSONArray()
            val subArr = d.optJSONArray("libSubdirs") ?: JSONArray()
            val blacklisted = d.optBoolean("blacklisted", false)
            val coreProtected = d.optBoolean("coreProtected", false)
            AmrPackagePreview(
                uriString = uriString,
                displayName = displayName,
                appid = d.optString("appid"),
                appName = d.optString("appName"),
                version = d.optString("version", "1.0.0"),
                category = d.optString("category"),
                fileSize = d.optLong("fileSize", 0L),
                iconBase64 = if (d.isNull("iconBase64")) null else d.optString("iconBase64").ifEmpty { null },
                detectedAbis = List(abisArr.length()) { i -> abisArr.optString(i) },
                libSubdirs = List(subArr.length()) { i -> subArr.optString(i) },
                certFileCount = d.optInt("certFileCount", 0),
                blacklisted = blacklisted,
                blacklistReason = if (d.isNull("blacklistReason")) null else d.optString("blacklistReason").ifEmpty { null },
                coreProtected = coreProtected,
                coreProtectedReason = if (d.isNull("coreProtectedReason")) null else d.optString("coreProtectedReason").ifEmpty { null },
                selectedForInstall = !blacklisted && !coreProtected,
            )
        }

    fun parseInstalledAppsResponse(json: String): Result<InstalledAppsState> {
        return try {
            val root = JSONObject(json)
            if (root.optInt("ret", -1) != 0) {
                return Result.failure(Exception(root.optString("message", "读取应用列表失败")))
            }
            val arr = root.optJSONArray("apps") ?: JSONArray()
            val apps = buildList {
                for (i in 0 until arr.length()) {
                    val o = arr.getJSONObject(i)
                    add(
                        InstalledPenApp(
                            appid = o.optString("appid"),
                            name = o.optString("name"),
                            version = o.optString("version", "1.0.0"),
                            category = o.optString("category"),
                            flag = o.optLong("flag", 0L),
                            isSystem = o.optBoolean("isSystem", false),
                            canUninstall = o.optBoolean("canUninstall", false),
                            canToggleDesktop = o.optBoolean("canToggleDesktop", false),
                            showOnDesktop = o.optBoolean("showOnDesktop", true),
                            isBlacklisted = o.optBoolean("isBlacklisted", false),
                            activeSlot = o.optString("activeSlot", "flat"),
                            installPath = o.optString("installPath"),
                            packageDir = o.optString("packageDir"),
                            iconBase64 = if (o.isNull("iconBase64")) null else o.optString("iconBase64").ifEmpty { null },
                        )
                    )
                }
            }
            Result.success(
                InstalledAppsState(
                    deviceModel = root.optString("deviceModel", "有道词典笔"),
                    platformId = root.optString("platformId", "almond_platform"),
                    isTwoTier = root.optBoolean("isTwoTier", false),
                    registryPath = root.optString("registryPath"),
                    installRoot = root.optString("installRoot"),
                    apps = apps,
                )
            )
        } catch (t: Throwable) {
            Result.failure(Exception("解析应用列表 JSON 失败: ${t.message}"))
        }
    }

    fun parseBlacklist(json: String): Result<List<BlacklistItem>> = unwrap(json) { root ->
        val arr = root.optJSONArray("data") ?: JSONArray()
        buildList {
            for (i in 0 until arr.length()) {
                val o = arr.getJSONObject(i)
                add(
                    BlacklistItem(
                        appid = o.optString("appid"),
                        name = o.optString("name"),
                        reason = o.optString("reason"),
                    )
                )
            }
        }
    }
}
