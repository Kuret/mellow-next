import java.security.MessageDigest
import java.util.Properties
import java.util.UUID
import java.util.zip.ZipFile
import java.util.zip.ZipInputStream

plugins {
    id("com.android.application") version "9.4.1"
    id("org.jetbrains.kotlin.plugin.compose") version "2.4.21"
}

val repository = rootDir.parentFile
val trial = providers.environmentVariable("MELLOW_TRIAL").orNull
val releaseKeys = listOf("MELLOW_RELEASE_ROOT", "MELLOW_RELEASE_URL", "MELLOW_RELEASE_CHANNEL", "MELLOW_RELEASE_BUILD")
val releaseConfig = releaseKeys.mapNotNull { name ->
    providers.environmentVariable(name).orNull?.let { name to it }
}.toMap()
val configured = releaseConfig.isNotEmpty()
// "true" builds Mellow Checks, which people can install. "browser" adds the
// real browser for the surface checks and is never given to anyone.
val deviceTestKind = providers.gradleProperty("mellowDeviceTests").orNull
val deviceTests = deviceTestKind == "true" || deviceTestKind == "browser"
val browserTests = deviceTestKind == "browser"
require(deviceTestKind == null || deviceTests) { "Set mellowDeviceTests to true or browser." }
require(!deviceTests || (!configured && trial == null))
require(!configured || trial == null) { "Trial builds cannot use the personal release channel." }
require(!configured || releaseConfig.size == releaseKeys.size) { "Set all four MELLOW_RELEASE variables." }
// Android refuses an update that doesn't have a higher number. A build for an
// update channel names its own. Any other build counts the commits before it.
fun commits(): Int {
    fun git(vararg arguments: String) = providers.exec {
        workingDir = repository
        commandLine("git", *arguments)
    }.standardOutput.asText.get().trim()
    if (!repository.resolve(".git").exists() || git("rev-parse", "--is-shallow-repository") == "true") {
        logger.warn("Without the full Git history this APK has version code 1 and can't update another build.")
        return 1
    }
    return git("rev-list", "--count", "HEAD").toInt()
}
val releaseCode = if (configured) {
    val code = releaseConfig.getValue("MELLOW_RELEASE_BUILD").toInt()
    require(code in 1..2_100_000_000) { "Invalid Android version code." }
    code
} else commits()
val variant = when {
    trial != null -> "pair"
    configured -> "channel"
    else -> null
}
val generated = repository.resolve("target/generated/android" + (variant?.let { "-$it" } ?: ""))
if (variant != null) layout.buildDirectory.set(file("build/$variant"))
if (deviceTests) layout.buildDirectory.set(file(if (browserTests) "build/browser-checks" else "build/checks"))
// GeckoView identifies a JavaScript prompt's principal in a localized
// heading. Extract the exact templates from the pinned runtime. The app
// compares the whole heading, never a URL substring in a site's message.
val gecko = "org.mozilla.geckoview:geckoview-omni:162.0.20261218144139"
val promptTemplates = generated.resolve("prompts")
val geckoArchive = configurations.create("geckoArchive") {
    isCanBeConsumed = false
    isTransitive = false
}
val buildPromptTemplates = tasks.register("buildPromptTemplates") {
    inputs.files(geckoArchive)
    outputs.dir(promptTemplates)
    doLast {
        val headings = sortedSetOf<String>()
        ZipFile(geckoArchive.singleFile).use { aar ->
            ZipInputStream(aar.getInputStream(aar.getEntry("assets/omni.ja"))).use { files ->
                while (true) {
                    val entry = files.nextEntry ?: break
                    if (!entry.name.endsWith("/commonDialogs.properties")) continue
                    val labels = Properties()
                    labels.load(files.readBytes().inputStream().reader(Charsets.UTF_8))
                    val format = labels.getProperty("ScriptDlgHeading") ?: continue
                    check(format.split("%S").size == 2 && '\n' !in format && '\r' !in format)
                    headings += format
                }
            }
        }
        check(headings.isNotEmpty())
        promptTemplates.mkdirs()
        promptTemplates.resolve("gecko-site-prompts.txt").writeText(headings.joinToString("\n"))
    }
}

val art = generated.resolve("art")
val buildArtwork = tasks.register<Exec>("buildArtwork") {
    workingDir = repository
    commandLine("python3", "scripts/android-artwork.py", art.absolutePath)
    inputs.files(fileTree(file("src/main/java")), fileTree(repository.resolve("artwork/lucide")),
        repository.resolve("scripts/android-artwork.py"), repository.resolve("artwork/stillwater.jpg"),
        repository.resolve("crates/compare/src/target.js"),
        repository.resolve("crates/compare/src/words.json"),
        repository.resolve("crates/session/src/site-icon.js"),
        repository.resolve("crates/address/data/adaway.txt"), fileTree(repository.resolve("crates/blocking/data")))
    outputs.dir(art)
}
// The lists and the scriptlet library stay separate files with their own
// licences. The app unpacks them once and checks each against this index.
val shippedFilters = generated.resolve("filters")
val packFilters = tasks.register("packFilters") {
    val lists = repository.resolve("resources/lists")
    val library = repository.resolve("resources/ublock")
    val sources = mapOf(
        "lists" to fileTree(lists).apply { exclude("**/*.py", "**/*.mjs") },
        "ublock" to fileTree(library).apply { exclude("build.mjs") },
    )
    inputs.files(sources.values).withPathSensitivity(PathSensitivity.RELATIVE)
    outputs.dir(shippedFilters)
    doLast {
        shippedFilters.deleteRecursively()
        val root = shippedFilters.resolve("blocking")
        val index = sortedMapOf<String, String>()
        for ((name, files) in sources) for (file in files) {
            val path = name + "/" + file.relativeTo(files.dir).invariantSeparatorsPath
            val bytes = file.readBytes()
            // The asset merger would unpack a .gz file and change its name.
            val asset = if (path.endsWith(".gz")) "$path.dat" else path
            root.resolve(asset).apply { parentFile.mkdirs() }.writeBytes(bytes)
            index[path] = MessageDigest.getInstance("SHA-256").digest(bytes)
                .joinToString("") { "%02x".format(it) }
        }
        for (needed in listOf("ublock/library.json", "ublock/pin.json", "ublock/LICENSE.txt"))
            check(needed in index) { "The APK needs $needed." }
        check(index.keys.any { it.startsWith("lists/") }) { "The APK needs the shipped lists." }
        root.resolve("index.txt").writeText(index.entries.joinToString("") { "${it.value}  ${it.key}\n" })
    }
}
val blockerExtension = generated.resolve("extension")
val buildBlocker = tasks.register<Exec>("buildBlocker") {
    workingDir = repository
    val output = blockerExtension.resolve("blocker")
    commandLine("python3", "helpers/blocker-extension/build.py", "--android", output.absolutePath)
    inputs.files(fileTree(repository.resolve("helpers/blocker-extension")).apply { exclude("target/**", "tests/**") },
        fileTree(repository.resolve("crates/blocking")), fileTree(repository.resolve("crates/address")),
        fileTree(repository.resolve("vendor")), repository.resolve("resources/ublock/library.json"),
        repository.resolve("rust-toolchain.toml"))
    outputs.dir(blockerExtension)
    // A file that the extension no longer has must not stay in the APK.
    doFirst { output.deleteRecursively() }
}
fun Exec.configureCore(mode: String) {
    workingDir = repository
    commandLine("bash", "scripts/android-core.sh", mode)
    inputs.files(fileTree(repository.resolve("crates")), repository.resolve("Cargo.lock"),
        repository.resolve("Cargo.toml"), repository.resolve("rust-toolchain.toml"),
        repository.resolve("scripts/android-core.sh"))
    inputs.property("trial", trial.orEmpty())
    if (trial != null) environment("MELLOW_TRIAL", trial)
    inputs.property("release", releaseConfig)
    if (configured) {
        environment(releaseConfig)
        inputs.file(releaseConfig.getValue("MELLOW_RELEASE_ROOT"))
    }
}

// JVM test peers have no release identity. A new commit alone must not
// change the native libraries and executables on the test classpath.
val testRevision = "0".repeat(40)
val buildBindings = tasks.register<Exec>("buildBindings") {
    configureCore("--bindings")
    environment("MELLOW_BUILD_REVISION", testRevision)
    outputs.dir(generated.resolve("kotlin"))
}
val buildCore = tasks.register<Exec>("buildCore") {
    configureCore("--jni")
    // A native or UI change can move HEAD without touching a Rust source.
    // In a source archive the revision is already a tracked input below.
    if (repository.resolve(".git").exists()) {
        val revision = providers.exec {
            workingDir = repository
            commandLine("git", "rev-parse", "--verify", "HEAD")
        }.standardOutput.asText.map { it.trim() }
        inputs.property("revision", revision)
    }
    outputs.dir(generated.resolve("jniLibs"))
}

android {
    namespace = "app.mellownext.lab"
    compileSdk { version = release(37) { minorApiLevel = 2 } }
    defaultConfig {
        applicationId = "app.mellownext"
        if (deviceTests) {
            applicationIdSuffix = if (browserTests) ".checks.browser" else ".checks"
            testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        }
        minSdk = 26
        targetSdk = 37
        versionCode = releaseCode
        manifestPlaceholders["mellowChannel"] = releaseConfig["MELLOW_RELEASE_CHANNEL"] ?: "off"
        buildConfigField("boolean", "RELEASE_UPDATES", configured.toString())
        buildConfigField("boolean", "PREVIEW_RELEASE", (releaseConfig["MELLOW_RELEASE_CHANNEL"] == "preview").toString())
        versionName = "0.1.0"
        if (trial != null) {
            val scope = UUID.fromString(trial.substringAfterLast('#')).toString().replace("-", "")
            applicationIdSuffix = ".trial.t${scope.take(12)}"
        }
        ndk { abiFilters += if (trial == null) listOf("arm64-v8a", "x86_64") else listOf("arm64-v8a") }
    }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    testOptions.unitTests.isIncludeAndroidResources = true
    val checks = file("src/deviceCheck/shared").absolutePath
    if (deviceTests) {
        sourceSets["main"].kotlin.directories.add(checks)
        sourceSets["main"].manifest.srcFile("src/deviceCheck/AndroidManifest.xml")
        sourceSets["androidTest"].kotlin.directories.add(
            file(if (browserTests) "src/deviceCheck/browser/kotlin" else "src/deviceCheck/kotlin").absolutePath)
        if (browserTests) sourceSets["debug"].manifest.srcFile("src/deviceCheck/browser/AndroidManifest.xml")
    } else {
        sourceSets["test"].kotlin.directories.add(checks)
    }
    sourceSets["main"].apply {
        res.directories.add(art.resolve("res").absolutePath)
        assets.directories.add(art.resolve("assets").absolutePath)
        assets.directories.add(promptTemplates.absolutePath)
        assets.directories.add(shippedFilters.absolutePath)
        assets.directories.add(blockerExtension.absolutePath)
        kotlin.directories.add(generated.resolve("kotlin").absolutePath)
        jniLibs.directories.add(generated.resolve("jniLibs").absolutePath)
    }
    packaging.jniLibs.keepDebugSymbols += "**/libjnidispatch.so"
    packaging.resources.excludes += listOf("META-INF/DEPENDENCIES", "META-INF/{AL2.0,LGPL2.1}")
}
tasks.named("preBuild").configure { dependsOn(buildBindings, buildArtwork, buildPromptTemplates, packFilters, buildBlocker) }

tasks.matching { it.name.startsWith("merge") && it.name.endsWith("JniLibFolders") }
    .configureEach { dependsOn(buildCore) }

dependencies {
    if (deviceTests) {
        androidTestImplementation("androidx.test:runner:1.7.0")
        androidTestImplementation("androidx.test.ext:junit:1.3.0")
    }
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.18.1")
    testImplementation("androidx.compose.ui:ui-test-junit4")
    testRuntimeOnly("net.java.dev.jna:jna:5.18.1@jar")
    implementation(platform("androidx.compose:compose-bom:2026.12.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("androidx.webkit:webkit:1.18.0")
    implementation("androidx.camera:camera-camera2:1.7.0")
    implementation("androidx.camera:camera-lifecycle:1.7.0")
    implementation("androidx.camera:camera-view:1.7.0")
    implementation("com.google.zxing:core:3.6.0")
    implementation("net.java.dev.jna:jna:5.18.1@aar")
    implementation(gecko)
    geckoArchive("$gecko@aar")
}
val buildTestRelay = tasks.register<Exec>("buildTestRelay") {
    workingDir = repository
    dependsOn(buildBindings)
    environment("MELLOW_BUILD_REVISION", testRevision)
    commandLine("cargo", "build", "--locked", "-p", "mellow-lab", "-p", "mellow-relay",
        "-p", "mellow-session", "-p", "mellow-android-update")
}

// Give the five-client lab the same compiled test peer and JNA runtime
// as the JVM suite. No classpath discovery in the user's Gradle cache.
tasks.register("prepareHandoff") {
    dependsOn(buildTestRelay)
    val runtime = tasks.named<Test>("testDebugUnitTest").get().classpath
    val output = layout.buildDirectory.file("handoff/classpath")
    inputs.files(runtime)
    outputs.file(output)
    doLast { output.get().asFile.writeText(runtime.asPath) }
}

tasks.withType<Test>().configureEach {
    dependsOn(buildTestRelay)
    // Keep tests that share a screenshot directory or an external peer serial.
    if (listOf("mellowScreens", "mellowSwiftPeer", "mellowReleaseExercise").none { project.hasProperty(it) }) {
        maxParallelForks = 2
    }
    val binaries = repository.resolve("target/debug")
    val relay = binaries.resolve("mellow-lab")
    val personal = binaries.resolve("mellow-relay")
    inputs.files(relay, personal, binaries.resolve(System.mapLibraryName("mellow_session")))
    systemProperty("mellow.relay", personal.absolutePath)
    systemProperty("mellow.lab", relay.absolutePath)
    providers.gradleProperty("mellowScreens").orNull?.let {
        systemProperty("mellow.screens", File(it).absolutePath)
    }
    systemProperty("jna.library.path", binaries.absolutePath)
    providers.gradleProperty("mellowReleaseExercise").orNull?.let {
        check(configured)
        inputs.file(File(it, "signer.der"))
        inputs.file(binaries.resolve(System.mapLibraryName("mellow_android_update")))
        systemProperty("mellow.releaseExercise", File(it).absolutePath)
        outputs.upToDateWhen { false }
    }
    providers.gradleProperty("mellowSwiftPeer").orNull?.let {
        inputs.file(it)
        systemProperty("mellow.swiftPeer", it)
    }
}
