plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "com.chaff.app"
    compileSdk = 36
    ndkVersion = "27.2.12479018"

    defaultConfig {
        applicationId = "com.chaff.app"
        minSdk = 29
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"

        ndk {
            abiFilters += "arm64-v8a"
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
        debug {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlin {
        compilerOptions {
            jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
        }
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

val verifyChaffNative by tasks.registering {
    group = "verification"
    description = "Check the ARM64 Rust library before Android packaging."
    val library = layout.projectDirectory.file("src/main/jniLibs/arm64-v8a/libchaff_ffi.so").asFile
    doLast {
        if (!library.isFile || library.length() == 0L) {
            throw GradleException(
                "Missing or empty ${library.absolutePath}. Run scripts/build-android-rust.ps1 from the repository root.",
            )
        }
    }
}

tasks.named("preBuild") { dependsOn(verifyChaffNative) }

tasks.register("ensureNdk") {
    group = "rust"
    description = "Ensures the configured Android NDK is installed in the local Android SDK."
    val ndkDirProvider = androidComponents.sdkComponents.ndkDirectory
    doLast {
        val dir = ndkDirProvider.get().asFile
        println("NDK_READY=${dir.absolutePath}")
    }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2025.02.00")
    implementation(composeBom)
    implementation("androidx.activity:activity-compose:1.10.0")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.work:work-runtime-ktx:2.10.0")

    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
}
