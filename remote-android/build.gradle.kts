import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application") version "8.13.0"
    id("org.jetbrains.kotlin.android") version "2.2.21"
}

// Release signing lives outside the repo (see README). Without it the release APK is unsigned.
val signingFile = file("../../OpenPotato-private/remote-release.properties")
val signing = Properties().apply { if (signingFile.exists()) signingFile.inputStream().use(::load) }

android {
    namespace = "dev.openpotato.remote"
    compileSdk = 36

    defaultConfig {
        applicationId = "dev.openpotato.remote"
        minSdk = 26
        targetSdk = 36
        // versionCode = major * 10000 + minor * 100 + patch of versionName; Play needs it to grow.
        versionCode = 110
        versionName = "0.1.10"
    }

    signingConfigs {
        if (signingFile.exists()) create("release") {
            storeFile = File(signingFile.parentFile, signing.getProperty("storeFile"))
            storePassword = signing.getProperty("storePassword")
            keyAlias = signing.getProperty("keyAlias")
            keyPassword = signing.getProperty("keyPassword")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
            signingConfig = signingConfigs.findByName("release")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    // No Google-encrypted dependency metadata blob in the APK; it is only useful on Play.
    dependenciesInfo {
        includeInApk = false
        includeInBundle = false
    }
}

kotlin {
    compilerOptions { jvmTarget.set(JvmTarget.JVM_17) }
}

dependencies {
    implementation("com.google.android.gms:play-services-code-scanner:16.1.0")
    implementation("androidx.webkit:webkit:1.12.1")
    testImplementation("junit:junit:4.13.2")
}
