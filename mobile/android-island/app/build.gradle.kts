plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.sliy.islandlink"
    compileSdk = 34

    defaultConfig {
        applicationId = "com.sliy.islandlink"
        minSdk = 26
        targetSdk = 34
        versionCode = 3
        versionName = "0.0.3"
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }
}

dependencies {
    implementation("com.squareup.okhttp3:okhttp:4.12.0")
}
