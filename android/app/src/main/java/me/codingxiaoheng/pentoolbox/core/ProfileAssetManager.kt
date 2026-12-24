package me.codingxiaoheng.pentoolbox.core

import android.content.Context
import android.net.Uri
import java.io.File
import java.util.zip.ZipInputStream

class ProfileAssetManager(private val context: Context) {
    val profilesDir: File = File(context.filesDir, "profiles")
    private val markerFile: File = File(context.filesDir, "profiles_version.txt")

    fun ensureBundledProfilesExtracted() {
        val indexText = context.assets.open("profiles_index.txt").bufferedReader().use { it.readText() }
        val lines = indexText.lines().map { it.trim() }.filter { it.isNotEmpty() }
        val version = lines.firstOrNull { it.startsWith("#version:") }?.removePrefix("#version:") ?: "0"

        if (markerFile.exists() && markerFile.readText().trim() == version && profilesDir.isDirectory) {
            return
        }

        profilesDir.mkdirs()
        for (rel in lines) {
            if (rel.startsWith("#")) continue
            val dest = File(profilesDir, rel)
            dest.parentFile?.mkdirs()
            context.assets.open("profiles/$rel").use { input ->
                dest.outputStream().use { output ->
                    input.copyTo(output)
                }
            }
        }
        markerFile.writeText(version)
    }

    fun listProfiles(): Result<List<ProfileItem>> {
        ensureBundledProfilesExtracted()
        return NativeBridge.parseProfiles(NativeBridge.nativeListProfiles(profilesDir.absolutePath))
    }

    fun importProfileZip(uri: Uri): Result<String> {
        return try {
            ensureBundledProfilesExtracted()
            val tempDir = File(context.cacheDir, "profile_import_${System.currentTimeMillis()}")
            tempDir.mkdirs()
            try {
                context.contentResolver.openInputStream(uri)?.use { stream ->
                    ZipInputStream(stream).use { zis ->
                        var entry = zis.nextEntry
                        while (entry != null) {
                            val cleanName = entry.name.replace('\\', '/').trimStart('/')
                            if (cleanName.contains("..")) {
                                throw SecurityException("Unsafe zip entry: ${entry.name}")
                            }
                            val target = File(tempDir, cleanName)
                            if (!target.canonicalPath.startsWith(tempDir.canonicalPath)) {
                                throw SecurityException("Zip slip detected: ${entry.name}")
                            }
                            if (entry.isDirectory) {
                                target.mkdirs()
                            } else {
                                target.parentFile?.mkdirs()
                                target.outputStream().use { out -> zis.copyTo(out) }
                            }
                            zis.closeEntry()
                            entry = zis.nextEntry
                        }
                    }
                } ?: return Result.failure(Exception("Cannot open selected zip file"))

                val profileJsonFile = tempDir.walkTopDown().firstOrNull { it.isFile && it.name == "profile.json" }
                    ?: return Result.failure(Exception("Zip does not contain profile.json"))
                val obj = org.json.JSONObject(profileJsonFile.readText())
                val id = obj.optString("id").trim()
                if (id.isEmpty() || id.contains('/') || id.contains("..")) {
                    return Result.failure(Exception("Invalid profile id in profile.json"))
                }
                val destDir = File(profilesDir, id)
                destDir.deleteRecursively()
                destDir.mkdirs()
                profileJsonFile.parentFile?.copyRecursively(destDir, overwrite = true)
                Result.success(id)
            } finally {
                tempDir.deleteRecursively()
            }
        } catch (t: Throwable) {
            Result.failure(t)
        }
    }
}
