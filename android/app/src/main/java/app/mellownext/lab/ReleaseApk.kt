package app.mellownext.lab

import android.content.Context
import android.content.pm.ApplicationInfo
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.content.pm.Signature
import android.os.Build
import java.io.File
import java.io.IOException
import java.io.OutputStream
import java.security.MessageDigest
import java.util.zip.ZipFile
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive

private const val PERSONAL_APP = "app.mellownext"
private val digestFormat = Regex("[0-9a-f]{64}")

internal data class ReleaseApk(val build: Int, val bytes: Long, val sha256: String) {
    init {
        require(build in 1..2_100_000_000 && bytes in 1..2L * 1024 * 1024 * 1024)
        require(sha256.matches(digestFormat))
    }

    val filename
        get() = "Mellow-Next-$build.apk"

    // A trusted TUF target and an upgrade of this installation are separate
    // requirements. Only compare the current APK signers. A new signer or
    // key rotation needs an independently reviewed build.
    @Suppress("DEPRECATION")
    fun verify(context: Context, installed: Int, file: File) {
        require(context.packageName == PERSONAL_APP && file.isFile && file.length() == bytes)
        val flags =
            if (Build.VERSION.SDK_INT >= 28) PackageManager.GET_SIGNING_CERTIFICATES
            else PackageManager.GET_SIGNATURES
        val pm = context.packageManager
        val current = pm.getPackageInfo(PERSONAL_APP, flags)
        val target = requireNotNull(pm.getPackageArchiveInfo(file.absolutePath, flags))
        require(upgrades(current, target, installed))
        require(hasLibraries(file, Build.SUPPORTED_ABIS))
    }

    internal fun upgrades(current: PackageInfo, target: PackageInfo, installed: Int): Boolean {
        if (
            current.packageName != PERSONAL_APP ||
                target.packageName != PERSONAL_APP ||
                installed <= 0 ||
                current.code() != installed.toLong() ||
                build <= installed ||
                target.code() != build.toLong() ||
                !target.splitNames.isNullOrEmpty()
        )
            return false
        val old = current.applicationInfo ?: return false
        val app = target.applicationInfo ?: return false
        if (app.flags and ApplicationInfo.FLAG_TEST_ONLY != 0) return false
        if (
            app.minSdkVersion > Build.VERSION.SDK_INT || app.targetSdkVersion < old.targetSdkVersion
        )
            return false
        if (
            app.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0 &&
                old.flags and ApplicationInfo.FLAG_DEBUGGABLE == 0
        )
            return false
        val signers = current.currentSigners() ?: return false
        return target.currentSigners() == signers
    }

    // Only export to a new document after approval. Re-hash the exact bytes
    // copied out of the private cache, including on a later save attempt.
    suspend fun export(source: File, output: OutputStream) {
        if (!source.isFile || source.length() != bytes) throw IOException()
        val digest = MessageDigest.getInstance("SHA-256")
        var count = 0L
        source.inputStream().use { file ->
            val buffer = ByteArray(128 * 1024)
            while (true) {
                currentCoroutineContext().ensureActive()
                val n = file.read(buffer)
                if (n < 0) break
                count += n
                if (count > bytes) throw IOException()
                digest.update(buffer, 0, n)
                output.write(buffer, 0, n)
            }
        }
        val sum = digest.digest().joinToString("") { "%02x".format(it) }
        if (count != bytes || sum != sha256) throw IOException()
    }
}

@Suppress("DEPRECATION")
private fun PackageInfo.code() =
    if (Build.VERSION.SDK_INT >= 28) longVersionCode else versionCode.toLong()

@Suppress("DEPRECATION", "PackageManagerGetSignatures")
private fun PackageInfo.currentSigners(): Set<Signature>? {
    val certificates =
        if (Build.VERSION.SDK_INT >= 28) signingInfo?.apkContentsSigners else signatures
    if (certificates.isNullOrEmpty() || certificates.any { it.toByteArray().isEmpty() }) return null
    return certificates.toSet().takeIf { it.size == certificates.size }
}

internal fun hasLibraries(file: File, abis: Array<out String>): Boolean =
    ZipFile(file).use { apk ->
        abis.any { abi ->
            val libraries =
                listOf(
                    "libmellow_session.so",
                    "libmellow_android_update.so",
                    "libxul.so",
                    "libjnidispatch.so",
                )
            libraries.all { name -> (apk.getEntry("lib/$abi/$name")?.size ?: 0L) > 0 }
        }
    }
