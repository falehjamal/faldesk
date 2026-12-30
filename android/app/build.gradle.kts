plugins { id("com.android.application") }

// Semua hasil build berkumpul di `target/`, yang tidak ikut git.
val out = rootDir.resolve("../target/android")
layout.buildDirectory = out.resolve("app")

// Satu nomor versi untuk semua sistem, dari Cargo.toml.
val version = Regex("""(?m)^version = "(.+)"$""").find(rootDir.resolve("../Cargo.toml").readText())!!.groupValues[1]

// Kunci rilis hanya ada di secret GitHub dan di PC pemiliknya. Tanpa itu APK
// ditandatangani kunci uji, yang tidak bisa memperbarui aplikasi hasil rilis.
val keystore: String? = System.getenv("FALDESK_KEYSTORE")?.takeIf { it.isNotBlank() }

android {
    namespace = "id.faleh.faldesk"
    compileSdk = 36
    ndkVersion = "28.2.13676358"
    defaultConfig {
        applicationId = "id.faleh.faldesk"
        minSdk = 26
        targetSdk = 36
        versionCode = version.split('.').fold(0) { all, part -> all * 100 + part.toInt() }
        versionName = version
    }
    if (keystore != null) signingConfigs.create("rilis") {
        storeFile = file(keystore)
        storePassword = System.getenv("FALDESK_KEYSTORE_PASSWORD")
        keyAlias = "faldesk"
        keyPassword = storePassword
    }
    buildTypes.getByName("release") { signingConfig = signingConfigs.getByName(if (keystore != null) "rilis" else "debug") }
}

dependencies { testImplementation("junit:junit:4.13.2") }

// Pustaka Rust, diisi oleh `build.sh`.
androidComponents { onVariants { it.sources.jniLibs?.addStaticSourceDirectory(out.resolve("jniLibs").apply { mkdirs() }.path) } }
