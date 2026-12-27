// The Android app: an activity that hands its surface to GPUI, and the shared module's services.
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

// The app's version is the Cargo workspace's, which the release branch and the nightly build set
// (scripts/set-version.sh). CI passes a growing versionCode (-Pmothr.versionCode) and can narrow
// the ABIs (-Pmothr.abis=arm64-v8a); Gobley builds the Rust side for the same ABIs.
val mothrVersion: String = rootProject.file("../../Cargo.toml").readLines()
    .first { it.startsWith("version = ") }
    .substringAfter('"').substringBefore('"')
val mothrVersionCode: Int = providers.gradleProperty("mothr.versionCode").orNull?.toInt() ?: 1
val mothrAbis: List<String> = providers.gradleProperty("mothr.abis").orNull
    ?.split(',')?.map { it.trim() }?.filter { it.isNotEmpty() }
    ?: listOf("arm64-v8a", "x86_64")

// Release signing comes from the environment (CI decodes the keystore from a secret). Without
// it, release builds fall back to the debug key so they still build and install locally.
val releaseKeystore: String? = providers.environmentVariable("MOTHR_KEYSTORE").orNull

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
}

kotlin {
    compilerOptions { jvmTarget.set(JvmTarget.JVM_17) }
}

android {
    namespace = "dev.mothr.mobile"
    compileSdk = 36
    ndkVersion = "28.2.13676358"

    defaultConfig {
        applicationId = "dev.mothr.mobile"
        minSdk = 26
        targetSdk = 36
        versionCode = mothrVersionCode
        versionName = mothrVersion
        ndk { abiFilters += mothrAbis }
    }
    signingConfigs {
        if (releaseKeystore != null) {
            create("release") {
                storeFile = file(releaseKeystore)
                storePassword = providers.environmentVariable("MOTHR_KEYSTORE_PASSWORD").orNull
                keyAlias = providers.environmentVariable("MOTHR_KEY_ALIAS").orNull
                keyPassword = providers.environmentVariable("MOTHR_KEY_PASSWORD").orNull
            }
        }
    }
    buildTypes {
        release {
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
            // R8: shrink, optimize and obfuscate the Kotlin side, drop unused resources.
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
    }
    // Android 13+ has only a vector emoji font, which GPUI can't draw; it takes this one from
    // the APK's assets (fonts/NotoColorEmoji.ttf).
    sourceSets.getByName("main").assets.srcDir("../../../crates/mothr-mobile/assets")
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    packaging {
        resources.excludes += "/META-INF/{AL2.0,LGPL2.1}"
    }
}

dependencies {
    implementation(project(":shared"))
    implementation(libs.androidx.core)
    implementation(libs.androidx.splashscreen)
    // JNA 5.17+ supports 16 KB page sizes (required on newer Android).
    implementation("${libs.jna.get()}@aar")
}
