plugins {
    id("com.android.application")
}

android {
    namespace = "app.renheim.client"
    compileSdk = 35

    defaultConfig {
        applicationId = "app.renheim.client"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "0.1.0"
    }

    buildTypes {
        debug {
            isMinifyEnabled = false
        }
        release {
            isMinifyEnabled = false
            // Production builds should supply an external signingConfig and enforce HTTPS-only.
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    sourceSets {
        getByName("main") {
            assets.srcDirs("src/main/assets")
        }
    }
}

// Zero external runtime dependencies: pure Android framework WebView shell reusing web/dist verbatim.
