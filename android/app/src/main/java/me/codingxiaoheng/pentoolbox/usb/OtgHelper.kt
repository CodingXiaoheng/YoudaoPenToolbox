package me.codingxiaoheng.pentoolbox.usb

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.provider.Settings
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

object OtgHelper {
    fun isOtgSwitchDisabled(context: Context): Boolean {
        val cr = context.contentResolver
        return try {
            Settings.Global.getInt(cr, "persist.sys.oplus.otg_support", -1) == 0 ||
                Settings.Secure.getInt(cr, "persist.sys.oplus.otg_support", -1) == 0 ||
                Settings.Global.getInt(cr, "otg_switch", -1) == 0
        } catch (_: Exception) {
            false
        }
    }

    fun openSystemOtgSettings(context: Context) {
        val candidates = listOf(
            Intent("oplus.intent.action.settings.SYSTEM_MORE_SERVICE").addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            Intent().apply {
                component = ComponentName(
                    "com.android.settings",
                    "com.oplus.settings.OplusSettingsActivity\$SystemMoreServiceActivity",
                )
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            },
            Intent(Settings.ACTION_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        )
        for (intent in candidates) {
            try {
                context.startActivity(intent)
                return
            } catch (_: Exception) {
            }
        }
    }

    suspend fun enableOtgViaRoot(context: Context): Result<Unit> = withContext(Dispatchers.IO) {
        try {
            val cmd = "settings put global persist.sys.oplus.otg_support 1; " +
                "if [ -e /sys/class/oplus_chg/usb/otg_switch ]; then echo 1 > /sys/class/oplus_chg/usb/otg_switch; fi"
            val proc = ProcessBuilder("su", "-c", cmd)
                .redirectErrorStream(true)
                .start()
            val out = proc.inputStream.bufferedReader().use { it.readText().trim() }
            val rc = proc.waitFor()
            if (rc != 0) {
                return@withContext Result.failure(
                    Exception("su 执行失败 (code=$rc)${if (out.isNotEmpty()) ": $out" else ""}")
                )
            }
            delay(800)
            if (isOtgSwitchDisabled(context)) {
                return@withContext Result.failure(Exception("已尝试开启，但系统 OTG 开关仍为关闭状态"))
            }
            Result.success(Unit)
        } catch (t: Throwable) {
            Result.failure(Exception("无法调用 su 开启 OTG: ${t.message}"))
        }
    }
}
