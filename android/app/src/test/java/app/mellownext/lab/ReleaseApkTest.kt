package app.mellownext.lab

import android.content.pm.ApplicationInfo
import android.content.pm.PackageInfo
import android.content.pm.Signature
import android.content.pm.SigningInfo
import android.os.Build
import android.os.ParcelFileDescriptor
import java.io.File
import java.io.IOException
import java.security.MessageDigest
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35])
class ReleaseApkTest {
    @get:Rule val folder = TemporaryFolder()

    @Suppress("DEPRECATION")
    private fun metadata(code: Int = 42, certificate: Int = 1): PackageInfo {
        val certs = arrayOf(Signature(byteArrayOf(certificate.toByte())))
        return PackageInfo().apply {
            packageName = "app.mellownext"
            applicationInfo =
                ApplicationInfo().apply {
                    minSdkVersion = 26
                    targetSdkVersion = 37
                }
            if (Build.VERSION.SDK_INT >= 28) {
                longVersionCode = code.toLong()
                signingInfo = SigningInfo().also { shadowOf(it).setSignatures(certs) }
            } else {
                versionCode = code
                signatures = certs
            }
        }
    }

    private fun release(file: File) =
        ReleaseApk(
            42,
            file.length(),
            MessageDigest.getInstance("SHA-256").digest(file.readBytes()).joinToString("") {
                "%02x".format(it)
            },
        )

    @Test
    @Config(sdk = [26, 35])
    fun requireExactlyTheInstalledSignerAndAdvertisedPersonalPackage() {
        val apk = ReleaseApk(42, 1, "10".repeat(32))
        val current = metadata(41)
        assertTrue(apk.upgrades(current, metadata(), 41))
        assertFalse(apk.upgrades(current, metadata(), 40))
        assertFalse(apk.upgrades(current, metadata(43), 41))
        assertFalse(apk.upgrades(metadata(42), metadata(), 42))
        assertFalse(apk.upgrades(metadata(43), metadata(), 43))
        assertFalse(apk.upgrades(current, metadata(certificate = 2), 41))
        assertFalse(apk.upgrades(current, metadata().apply { packageName += ".trial.t8" }, 41))
        assertFalse(
            apk.upgrades(current, metadata().apply { splitNames = arrayOf("optional") }, 41)
        )
        assertFalse(
            apk.upgrades(current, metadata().apply { applicationInfo!!.minSdkVersion = 99 }, 41)
        )
        assertFalse(
            apk.upgrades(current, metadata().apply { applicationInfo!!.targetSdkVersion = 26 }, 41)
        )
        assertFalse(
            apk.upgrades(
                current,
                metadata().apply { applicationInfo!!.flags = ApplicationInfo.FLAG_TEST_ONLY },
                41,
            )
        )
        assertFalse(
            apk.upgrades(
                current,
                metadata().apply { applicationInfo!!.flags = ApplicationInfo.FLAG_DEBUGGABLE },
                41,
            )
        )
        if (Build.VERSION.SDK_INT >= 28) {
            val old = metadata(41)
            val rotated = metadata(certificate = 5)
            shadowOf(rotated.signingInfo!!)
                .setPastSigningCertificates(old.signingInfo!!.apkContentsSigners)
            assertFalse(apk.upgrades(old, rotated, 41))
            assertFalse(apk.upgrades(old, metadata().apply { signingInfo = null }, 41))
            assertFalse(apk.upgrades(old, metadata().apply { longVersionCode = 0x10000002a }, 41))
        }
    }

    @Test
    fun eachRequiredLibraryHasToBeInTheSameAbi() {
        fun apk(last: String): File {
            val file = folder.newFile()
            ZipOutputStream(file.outputStream()).use { zip ->
                for (lib in
                    listOf(
                        "arm64-v8a/libmellow_session",
                        "arm64-v8a/libmellow_android_update",
                        "arm64-v8a/libxul",
                        "$last/libjnidispatch",
                    )) {
                    zip.putNextEntry(ZipEntry("lib/$lib.so"))
                    zip.write(1)
                    zip.closeEntry()
                }
            }
            return file
        }
        assertFalse(hasLibraries(apk("x86_64"), arrayOf("arm64-v8a", "x86_64")))
        val file = apk("arm64-v8a")
        assertFalse(hasLibraries(file, arrayOf("x86_64")))
        assertTrue(hasLibraries(file, arrayOf("arm64-v8a")))
    }

    @Test
    fun onlyACompleteVerifiedCopyCanReachANewDocument() = runBlocking {
        val data = ByteArray(184321) { (it % 213).toByte() }
        val source = folder.newFile().also { it.writeBytes(data) }
        val apk = release(source)
        val output = folder.newFile()
        suspend fun save() {
            writeNewDocument(
                ParcelFileDescriptor.open(output, ParcelFileDescriptor.MODE_READ_WRITE)
            ) {
                apk.export(source, it)
            }
        }
        save()
        assertArrayEquals(data, output.readBytes())
        output.writeText("Saved release")
        assertTrue(runCatching { save() }.exceptionOrNull() is IOException)
        assertEquals("Saved release", output.readText())
        output.writeBytes(byteArrayOf())
        data[data.lastIndex] = (1 + data.last()).toByte()
        for (replacement in listOf(data, data.copyOf(1), data.copyOf(data.size + 1))) {
            source.writeBytes(replacement)
            assertTrue(runCatching { save() }.exceptionOrNull() is IOException)
            assertEquals(0, output.length())
        }
    }
}
