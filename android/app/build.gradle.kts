plugins {
    id("com.android.application") version "9.4.1"
    id("org.jetbrains.kotlin.plugin.compose") version "2.4.21"
}

val repository = rootDir.parentFile
val generated = repository.resolve("target/generated/android")
val buildCore = tasks.register<Exec>("buildCore") {
    workingDir = repository
    commandLine("bash", "scripts/android-core.sh")
    inputs.files(fileTree(repository.resolve("crates")), repository.resolve("Cargo.lock"),
        repository.resolve("Cargo.toml"), repository.resolve("rust-toolchain.toml"),
        repository.resolve("scripts/android-core.sh"))
    outputs.dir(generated)
}

android {
    namespace = "app.mellownext.lab"
    compileSdk { version = release(37) { minorApiLevel = 2 } }
    defaultConfig {
        applicationId = "app.mellownext.lab"
        minSdk = 26
        targetSdk = 37
        versionCode = 1
        versionName = "0.1.0"
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
    }
    buildFeatures { compose = true }
    sourceSets["main"].apply {
        kotlin.directories.add(generated.resolve("kotlin").absolutePath)
        jniLibs.directories.add(generated.resolve("jniLibs").absolutePath)
    }
    packaging.jniLibs.keepDebugSymbols += "**/libjnidispatch.so"
    packaging.resources.excludes += listOf("META-INF/DEPENDENCIES", "META-INF/{AL2.0,LGPL2.1}")
}
tasks.named("preBuild").configure { dependsOn(buildCore) }

dependencies {
    testImplementation("junit:junit:4.13.2")
    testRuntimeOnly("net.java.dev.jna:jna:5.18.1@jar")
    implementation(platform("androidx.compose:compose-bom:2026.12.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("net.java.dev.jna:jna:5.18.1@aar")
    implementation("org.mozilla.geckoview:geckoview-omni:162.0.20261218144139")
}
val buildTestRelay = tasks.register<Exec>("buildTestRelay") {
    workingDir = repository
    dependsOn(buildCore)
    commandLine("cargo", "build", "--locked", "-p", "mellow-lab")
}

tasks.withType<Test>().configureEach {
    dependsOn(buildTestRelay)
    val binaries = repository.resolve("target/debug")
    val relay = binaries.resolve("mellow-lab")
    inputs.files(relay, binaries.resolve(System.mapLibraryName("mellow_session")))
    systemProperty("mellow.lab", relay.absolutePath)
    systemProperty("jna.library.path", binaries.absolutePath)
    providers.gradleProperty("mellowSwiftPeer").orNull?.let {
        inputs.file(it)
        systemProperty("mellow.swiftPeer", it)
    }
}
