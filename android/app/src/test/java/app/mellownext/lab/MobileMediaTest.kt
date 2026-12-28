package app.mellownext.lab

import android.Manifest
import android.view.View
import androidx.activity.ComponentActivity
import app.mellownext.core.Session
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35])
class MobileMediaTest {
    @get:Rule val folder = TemporaryFolder()
    private val origin = "https://lake.example:8443"
    private val address = "$origin/call"
    private var now = 100L
    private val media = MobileMedia { now }
    private val replies = mutableListOf<Boolean>()
    private val camera = DeviceInput.Camera
    private val audio = DeviceInput.Microphone
    private val both = DeviceInput.Both

    private fun pages(run: (MobileTab, MobileTab, ComponentActivity) -> Unit) {
        val window = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = window.get()
        val app = shadowOf(activity.application)
        try {
            app.denyPermissions(Manifest.permission.CAMERA, Manifest.permission.RECORD_AUDIO)
            Session.open(folder.newFolder().path, null).use { core ->
                core.openUrl("", address)
                fun open(engine: Engine) =
                    MobileTab(
                            core.sidebar().rows.single(),
                            engine,
                            { _, _ -> },
                            { _, _ -> fail() },
                            MobileSites(core.mobileSiteId()),
                            accessOwner = { true },
                            media = media,
                        )
                        .also { page ->
                            page.access.attach(View(activity)) { it == address }
                            page.lifecycle(true, true)
                            page.started()
                            page.committed(address, true)
                            page.finished(true)
                        }
                val gecko = open(Engine.Gecko)
                val chrome = open(Engine.Chromium)
                try {
                    run(gecko, chrome, activity)
                } finally {
                    gecko.destroy()
                    chrome.destroy()
                }
            }
        } finally {
            app.denyPermissions(Manifest.permission.CAMERA, Manifest.permission.RECORD_AUDIO)
            window.pause().stop().destroy()
        }
    }

    private fun offer(tab: MobileTab, devices: DeviceInput = camera, source: String = origin) =
        media.offer(tab, source, devices, Any()) { replies.add(it) }

    @Test
    fun scannerPermissionIsNotSitePermission() = pages { tab, other, activity ->
        val ticket = requireNotNull(tab.access.current)
        assertFalse(media.listen(tab, ticket, camera))
        val app = shadowOf(activity.application)
        app.grantPermissions(Manifest.permission.CAMERA)
        media.gesture(tab)
        assertFalse(offer(tab))
        assertFalse(media.listen(tab, ticket, both))
        assertTrue(media.listen(tab, ticket, camera))
        assertFalse(offer(tab))
        media.gesture(tab)
        assertFalse(offer(other))
        assertFalse(offer(tab, audio))
        assertFalse(offer(tab, both))
        assertFalse(offer(tab, camera, "https://lake.example"))
        assertFalse(offer(tab, camera, "http://lake.example:8443"))
        assertFalse(offer(tab, camera, "https://lake.example:8443@ridge.example"))
        assertFalse(media.canEnumerate(tab, arrayOf(Manifest.permission.RECORD_AUDIO)))
        assertFalse(media.canEnumerate(other, arrayOf(Manifest.permission.CAMERA)))
        assertTrue(media.canEnumerate(tab, arrayOf(Manifest.permission.CAMERA)))
        assertTrue(offer(tab))
        assertFalse(offer(tab))
        val prompt = requireNotNull(media.request)
        app.denyPermissions(Manifest.permission.CAMERA)
        media.answer(prompt, true)
        media.answer(prompt, true)
        assertEquals(listOf(false), replies)
        assertNull(media.grant)
    }

    @Test
    fun oldRequestsDoNotSurviveANewDocumentOrANewView() = pages { tab, other, activity ->
        shadowOf(activity.application).grantPermissions(Manifest.permission.CAMERA)
        val ticket = requireNotNull(tab.access.current)
        assertTrue(media.listen(tab, ticket, camera))
        media.gesture(tab)
        assertTrue(offer(tab))
        val first = requireNotNull(media.request)
        tab.started()
        tab.committed(address, true)
        tab.finished(true)
        assertFalse(media.listen(tab, ticket, camera))
        val current = requireNotNull(tab.access.current)
        assertTrue(media.listen(tab, current, camera))
        media.gesture(tab)
        assertTrue(offer(tab))
        media.answer(first, true)
        val second = requireNotNull(media.request)
        tab.access.attach(View(activity)) { true }
        media.answer(second, true)
        assertEquals(listOf(false, false), replies)
        val fresh = requireNotNull(tab.access.current)
        assertTrue(media.listen(tab, fresh, camera))
        media.gesture(tab)
        assertTrue(offer(tab))
        val third = requireNotNull(media.request)
        media.withdrawn(first.key)
        assertSame(third, media.request)
        media.withdrawn(third.key)
        media.answer(third, true)
        assertEquals(listOf(false, false), replies)
        assertFalse(media.listen(other, fresh, camera))
        assertNull(media.grant)
    }

    @Test
    fun gesturesAndReviewDeadlinesAreIndependent() = pages { tab, _, activity ->
        shadowOf(activity.application).grantPermissions(Manifest.permission.CAMERA)
        val ticket = requireNotNull(tab.access.current)
        assertTrue(media.listen(tab, ticket, camera))
        media.gesture(tab)
        now += 3000
        assertFalse(offer(tab))
        now += 57000
        media.gesture(tab)
        assertFalse(offer(tab))
        media.cancel(tab)
        assertTrue(media.listen(tab, ticket, camera))
        media.gesture(tab)
        assertTrue(offer(tab))
        val prompt = requireNotNull(media.request)
        now += 30000
        media.answer(prompt, true)
        assertTrue(media.listen(tab, ticket, camera))
        media.gesture(tab)
        assertTrue(offer(tab))
        tab.lifecycle(false, false)
        assertNull(media.request)
        assertEquals(listOf(false, false), replies)
        assertNull(media.grant)
    }

    @Test
    fun geckoReportsWhenTheLastActiveDeviceStops() = pages { tab, other, activity ->
        shadowOf(activity.application)
            .grantPermissions(Manifest.permission.CAMERA, Manifest.permission.RECORD_AUDIO)
        val first = requireNotNull(tab.access.current)
        assertTrue(media.listen(tab, first, both))
        media.gesture(tab)
        assertTrue(offer(tab, both))
        val prompt = requireNotNull(media.request)
        media.answer(prompt, true)
        assertEquals(listOf(true), replies)
        val grant = requireNotNull(media.grant)
        media.recording(tab, null)
        assertSame(grant, media.grant)
        assertFalse(media.listen(tab, first, both))
        media.recording(tab, both)
        media.recording(tab, audio)
        assertEquals(audio, grant.recording)
        tab.lifecycle(false, false)
        media.closed(other)
        assertSame(grant, media.grant)
        media.recording(tab, null)
        assertNull(media.grant)
        val second = requireNotNull(other.access.current)
        assertTrue(media.listen(other, second, both))
        media.gesture(other)
        assertTrue(offer(other, camera))
        media.answer(requireNotNull(media.request), true)
        media.recording(other, camera)
        media.recording(other, null)
        assertEquals(camera, media.grant?.devices)
        other.destroy()
        assertNull(media.grant)
        assertEquals(listOf(true, true), replies)
    }
}
