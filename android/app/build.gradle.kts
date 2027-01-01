import java.security.MessageDigest

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

val releaseKeystorePath = System.getenv("ANDROID_KEYSTORE_PATH")?.takeIf { it.isNotBlank() }
val releaseKeystorePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")?.takeIf { it.isNotBlank() }
val releaseKeyAlias = System.getenv("ANDROID_KEY_ALIAS")?.takeIf { it.isNotBlank() }
val releaseKeyPassword = System.getenv("ANDROID_KEY_PASSWORD")?.takeIf { it.isNotBlank() }
    ?: releaseKeystorePassword
val hasReleaseKeystore = releaseKeystorePath != null &&
    file(releaseKeystorePath).isFile &&
    releaseKeystorePassword != null &&
    releaseKeyAlias != null

android {
    namespace = "me.codingxiaoheng.pentoolbox"
    compileSdk = 36

    defaultConfig {
        applicationId = "me.codingxiaoheng.pentoolbox"
        minSdk = 26
        targetSdk = 35
        versionCode = System.getenv("APP_VERSION_CODE")?.toIntOrNull() ?: 4
        versionName = System.getenv("APP_VERSION_NAME")?.takeIf { it.isNotBlank() } ?: "0.1.3"

        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
    }

    signingConfigs {
        if (hasReleaseKeystore) {
            create("release") {
                storeFile = file(releaseKeystorePath!!)
                storePassword = releaseKeystorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            // Use custom release keystore when provided via env vars; otherwise fall back to debug
            // signing so CI/community release APKs remain directly installable on Android phones.
            signingConfig = if (hasReleaseKeystore) {
                signingConfigs.getByName("release")
            } else {
                signingConfigs.getByName("debug")
            }
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_11
        targetCompatibility = JavaVersion.VERSION_11
    }

    kotlinOptions {
        jvmTarget = "11"
    }

    buildFeatures {
        compose = true
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
        }
    }
}

val syncProfilesAssets = tasks.register("syncProfilesAssets") {
    val srcDir = rootProject.layout.projectDirectory.dir("../profiles")
    val dstDir = layout.projectDirectory.dir("src/main/assets/profiles")
    val idxFile = layout.projectDirectory.file("src/main/assets/profiles_index.txt")

    inputs.dir(srcDir)
    outputs.dir(dstDir)
    outputs.file(idxFile)

    doLast {
        val src = srcDir.asFile
        val dst = dstDir.asFile
        if (!src.isDirectory) {
            throw GradleException("Profiles directory not found: ${src.absolutePath}")
        }
        dst.deleteRecursively()
        dst.mkdirs()

        val relFiles = mutableListOf<String>()
        val md = MessageDigest.getInstance("SHA-256")
        src.walkTopDown()
            .filter { it.isFile }
            .sortedBy { it.relativeTo(src).invariantSeparatorsPath }
            .forEach { f ->
                val rel = f.relativeTo(src).invariantSeparatorsPath
                val out = File(dst, rel)
                out.parentFile.mkdirs()
                f.copyTo(out, overwrite = true)
                relFiles.add(rel)
                md.update(rel.toByteArray(Charsets.UTF_8))
                md.update(f.length().toString().toByteArray(Charsets.UTF_8))
                md.update(f.lastModified().toString().toByteArray(Charsets.UTF_8))
            }
        val hash = md.digest().joinToString("") { "%02x".format(it) }.take(16)
        val outIdx = idxFile.asFile
        outIdx.parentFile.mkdirs()
        outIdx.writeText(buildString {
            appendLine("#version:$hash")
            relFiles.forEach { appendLine(it) }
        })
    }
}

val syncLegalAssets = tasks.register("syncLegalAssets") {
    val rootDir = rootProject.layout.projectDirectory.dir("..")
    val licenseSrc = rootDir.file("LICENSE")
    val noticesSrc = rootDir.file("THIRD_PARTY_NOTICES.md")
    val assetsDir = layout.projectDirectory.dir("src/main/assets")

    inputs.files(licenseSrc, noticesSrc)
    outputs.files(assetsDir.file("LICENSE"), assetsDir.file("THIRD_PARTY_NOTICES.md"))

    doLast {
        val dst = assetsDir.asFile
        dst.mkdirs()
        listOf(licenseSrc.asFile to "LICENSE", noticesSrc.asFile to "THIRD_PARTY_NOTICES.md").forEach { (src, name) ->
            if (!src.isFile) {
                throw GradleException("Legal notice file not found: ${src.absolutePath}")
            }
            src.copyTo(File(dst, name), overwrite = true)
        }
    }
}

tasks.named("preBuild") {
    dependsOn(syncProfilesAssets, syncLegalAssets)
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.lifecycle.runtime.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.ui.graphics)
    implementation(libs.androidx.compose.ui.tooling.preview)
    implementation(libs.androidx.compose.material3)
    testImplementation(libs.junit)
}
