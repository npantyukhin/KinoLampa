plugins {
    id("com.android.application")
}

android {
    namespace = "com.kusanagitsurugi.kinolampa"
    compileSdk = 34

    defaultConfig {
        applicationId = "com.npantyukhin.kinolampa"
        minSdk = 24
        targetSdk = 34
        versionCode = 16
        versionName = "0.7.0-alpha.3"

        ndk {
            val abiProp = project.findProperty("abi")?.toString()
            if (!abiProp.isNullOrBlank()) {
                abiFilters += abiProp.split(",").map { it.trim() }
            } else {
                abiFilters += listOf("armeabi-v7a", "arm64-v8a")
            }
        }
    }

    signingConfigs {
        create("release") {
            storeFile = file("../kinolampa-release.jks")
            storePassword = "kinolampa2026"
            keyAlias = "kinolampa"
            keyPassword = "kinolampa2026"
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("release")
        }
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
    }
}
