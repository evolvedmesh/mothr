// What the device does for the app, for Android (androidMain) and iOS (iosMain), behind the
// interfaces Gobley generates from crates/mothr-mobile. There is no UI here: the Rust crates draw
// every screen.
import gobley.gradle.Variant
import gobley.gradle.cargo.dsl.appleMobile
import gobley.gradle.cargo.profiles.CargoProfile
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

// -Pmothr.abis=arm64-v8a narrows what is built (CI, a quick build for the emulator).
val mothrAbis: List<String> = providers.gradleProperty("mothr.abis").orNull
    ?.split(',')?.map { it.trim() }?.filter { it.isNotEmpty() }
    ?: listOf("arm64-v8a", "x86_64")

plugins {
    alias(libs.plugins.kotlin.multiplatform)
    alias(libs.plugins.android.library)
    alias(libs.plugins.kotlin.atomicfu)
    alias(libs.plugins.gobley.cargo)
    alias(libs.plugins.gobley.uniffi)
}

// Gobley builds the crate for each target (libmothr.so per ABI, a static library for iOS) and
// generates the Kotlin bindings from it.
cargo {
    packageDirectory = layout.projectDirectory.dir("../../../crates/mothr-mobile")
    // Built for size (Cargo.toml).
    release.profile = CargoProfile("phone")
    builds.appleMobile {
        variants {
            buildTaskProvider.configure {
                additionalEnvironment.put("IPHONEOS_DEPLOYMENT_TARGET", "16.0")
            }
        }
    }
}

uniffi {
    generateFromLibrary {
        namespace = "mothr"
        packageName = "dev.mothr.bridge"
        variant = Variant.Debug
    }
}

kotlin {
    androidTarget {
        compilerOptions { jvmTarget.set(JvmTarget.JVM_17) }
    }
    listOf(iosArm64(), iosSimulatorArm64()).forEach { target ->
        target.binaries.framework {
            baseName = "MothrShared"
            isStatic = true
        }
    }

    sourceSets {
        commonMain.dependencies {
            implementation(libs.kotlinx.coroutines.core)
        }
        androidMain.dependencies {
            implementation(libs.androidx.core)
            implementation(libs.play.services.code.scanner)
        }
    }
}

android {
    namespace = "dev.mothr.mobile.shell"
    compileSdk = 36
    ndkVersion = "28.2.13676358"

    defaultConfig {
        minSdk = 26
        ndk { abiFilters += mothrAbis }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    // JNA 5.17+ supports 16 KB page sizes (required on newer Android).
    "androidMainImplementation"("${libs.jna.get()}@aar")
}
