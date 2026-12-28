package app.mellownext.lab

import android.net.Uri
import app.mellownext.release.AndroidPackage
import app.mellownext.release.AndroidUpdateInterface
import java.io.File
import java.io.IOException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35])
class MobileUpdatesTest {
    private val app
        get() = RuntimeEnvironment.getApplication().applicationContext

    private val output = Uri.parse("content://documents/approved")
    private val release = AndroidPackage(42, 374819, "ab".repeat(32))
    private val checks = AtomicInteger()
    private val requests = AtomicInteger()
    private val stops = AtomicInteger()
    private val closed = AtomicInteger()
    private val wait = CountDownLatch(1)
    private var staged: File? = null
    private var result: AndroidPackage? = release.copy()
    private var blockAt = ""
    private var failAt = ""

    private inner class Client : AndroidUpdateInterface, AutoCloseable {
        private fun pause(point: String) {
            if (point == blockAt) assertTrue(wait.await(4, TimeUnit.SECONDS))
            if (point == failAt) throw IOException()
        }

        override fun check(): AndroidPackage? {
            checks.incrementAndGet()
            pause("check")
            return result
        }

        override fun percent(): UByte = 56u

        override fun cancel() {
            stops.incrementAndGet()
            wait.countDown()
        }

        override fun close() {
            closed.incrementAndGet()
        }

        override fun stage(approved: AndroidPackage, directory: String): String {
            assertEquals(release, approved)
            val file = File(directory, "personal.apk")
            assertEquals(0, file.parentFile!!.list()!!.size)
            file.writeText("verified")
            staged = file
            requests.incrementAndGet()
            pause("download")
            return file.path
        }
    }

    private suspend fun MobileUpdates.expect(expected: UpdateStep) {
        withTimeout(4500) { while (step != expected) delay(2) }
    }

    @Test
    fun approvalIsImmutableAndPickerDenialDoesNotSave() = runBlocking {
        var saves = 0
        var verification = 0
        val old = File(app.cacheDir, "release-downloads/pending-crash")
        old.mkdirs()
        File(old, "part").writeText("incomplete")
        MobileUpdates(
                app,
                this,
                41,
                { Client() },
                { checked, file ->
                    assertEquals(42, checked.build)
                    assertEquals("verified", file.readText())
                    verification++
                },
                { _, file, uri ->
                    assertEquals(output, uri)
                    assertEquals(staged, file)
                    saves++
                },
            )
            .use {
                assertEquals(UpdateStep.Idle, it.step)
                assertEquals(0, checks.get())
                it.download()
                it.chosen(output)
                assertEquals(0, requests.get())
                it.checkNow()
                it.checkNow()
                it.expect(UpdateStep.Available)
                result!!.build = 999
                assertEquals(42, it.offer!!.build)
                assertEquals(1, checks.get())
                assertEquals(0, requests.get())
                assertEquals(1, closed.get())
                assertNull(it.choose())
                it.download()
                it.download()
                it.checkNow()
                it.expect(UpdateStep.Ready)
                assertEquals(1, requests.get())
                assertEquals(1, verification)
                assertEquals(2, closed.get())
                assertFalse(old.exists())
                it.chosen(output)
                assertEquals(0, saves)
                assertEquals("Mellow-Next-42.apk", it.choose())
                assertNull(it.choose())
                it.chosen(null)
                assertEquals(UpdateStep.Ready, it.step)
                assertEquals(0, saves)
                assertNotNull(it.choose())
                it.chosen(output)
                it.chosen(Uri.parse("content://elsewhere"))
                it.expect(UpdateStep.Saved)
                assertEquals(1, saves)
                assertFalse(staged!!.parentFile!!.exists())
            }
    }

    @Test
    fun noPackageIsOfferedOnMissingStaleOrFailedMetadata() = runBlocking {
        MobileUpdates(app, this, 41, { Client() }).use {
            result = null
            it.checkNow()
            it.expect(UpdateStep.Current)
            result = release.copy(build = 41)
            it.checkNow()
            it.expect(UpdateStep.CheckFailed)
            result = release.copy(sha256 = "00")
            it.checkNow()
            it.expect(UpdateStep.CheckFailed)
            result = release
            failAt = "check"
            it.checkNow()
            it.expect(UpdateStep.CheckFailed)
            assertNull(it.offer)
            assertEquals(4, closed.get())
            assertEquals(0, requests.get())
        }
    }

    @Test
    fun cancelledCheckIgnoresLateMetadata() = runBlocking {
        blockAt = "check"
        MobileUpdates(app, this, 41, { Client() }).use {
            it.checkNow()
            withTimeout(3000) { while (checks.get() == 0) delay(2) }
            it.cancel()
            it.expect(UpdateStep.Idle)
            assertNull(it.offer)
            assertEquals(1, stops.get())
            assertEquals(1, closed.get())
            it.checkNow()
            it.expect(UpdateStep.Available)
        }
    }

    @Test
    fun dismissCancelsTheNativeTransferAndRemovesPartialFile() = runBlocking {
        blockAt = "download"
        val updates =
            MobileUpdates(
                app,
                this,
                41,
                { Client() },
                { _, _ -> fail("Cancelled file reached Android") },
            )
        updates.checkNow()
        updates.expect(UpdateStep.Available)
        updates.download()
        withTimeout(3000) { while (requests.get() == 0) delay(2) }
        assertEquals(56, updates.percent())
        updates.close()
        updates.expect(UpdateStep.Idle)
        assertFalse(staged!!.parentFile!!.exists())
        updates.checkNow()
        assertEquals(1, checks.get())
        assertEquals(1, stops.get())
        assertEquals(2, closed.get())
    }

    @Test
    fun everyFailureOrDismissalRemovesStagingBeforeRetry() = runBlocking {
        for ((failure, expected) in
            listOf(
                "download" to UpdateStep.DownloadFailed,
                "signer" to UpdateStep.InvalidPackage,
                "write" to UpdateStep.SaveFailed,
                "dismiss" to UpdateStep.Idle,
            )) {
            failAt = failure
            MobileUpdates(
                    app,
                    this,
                    41,
                    { Client() },
                    { _, _ ->
                        if (failure == "signer") throw IllegalArgumentException()
                    },
                    { _, _, _ ->
                        assertEquals("write", failure)
                        throw IOException()
                    },
                )
                .use {
                    it.checkNow()
                    it.expect(UpdateStep.Available)
                    it.download()
                    if (failure == "write" || failure == "dismiss") {
                        it.expect(UpdateStep.Ready)
                        assertNotNull(it.choose())
                        if (failure == "dismiss") it.close()
                        it.chosen(output)
                    }
                    it.expect(expected)
                    assertNull(it.choose())
                    assertFalse(staged!!.parentFile!!.exists())
                }
        }
    }
}
