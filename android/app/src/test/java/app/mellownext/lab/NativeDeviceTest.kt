package app.mellownext.lab

import android.Manifest.permission.CAMERA
import android.Manifest.permission.RECORD_AUDIO
import android.net.Uri
import android.view.View
import android.webkit.PermissionRequest
import android.webkit.ServiceWorkerController
import android.webkit.WebView
import androidx.activity.ComponentActivity
import app.mellownext.core.Session
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.mozilla.gecko.util.GeckoBundle
import org.mozilla.geckoview.GeckoSession
import org.mozilla.geckoview.GeckoSession.MediaDelegate.RecordingDevice
import org.mozilla.geckoview.GeckoSession.PermissionDelegate
import org.mozilla.geckoview.GeckoSession.PermissionDelegate.MediaSource
import org.robolectric.Robolectric
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35], shadows = [ShadowWorkers::class])
class NativeDeviceTest {
    @get:Rule val folder = TemporaryFolder()
    private val origin = "https://lake.example:8443"
    private val address = "$origin/call"
    private val media = MobileMedia()
    private val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    private val context
        get() = activity.get()

    private fun exercise(engine: Engine, run: (MobileTab) -> Unit) {
        val app = shadowOf(context.application)
        app.grantPermissions(CAMERA, RECORD_AUDIO)
        try {
            Session.open(folder.newFolder().path, null).use { core ->
                core.openUrl("", address)
                val page =
                    MobileTab(
                        core.sidebar().rows.single(),
                        engine,
                        { _, _ -> },
                        { _, _ -> fail() },
                        MobileSites(core.mobileSiteId()),
                        accessOwner = { true },
                        media = media,
                        filter = openFilter(),
                    )
                try {
                    run(page)
                } finally {
                    page.destroy()
                }
            }
        } finally {
            app.denyPermissions(CAMERA, RECORD_AUDIO)
            activity.pause().stop().destroy()
        }
    }

    private fun listen(page: MobileTab) {
        assertTrue(media.listen(page, requireNotNull(page.access.current), DeviceInput.Both))
        media.gesture(page)
    }

    private fun source(kind: String, type: String) =
        MediaSource::class
            .java
            .getDeclaredConstructor(GeckoBundle::class.java)
            .apply { isAccessible = true }
            .newInstance(
                GeckoBundle().apply {
                    putString("id", kind)
                    putString("mediaSource", kind)
                    putString("type", type)
                }
            )

    @Test
    fun onlyReviewedGeckoSourcesAreGrantedToTheLiveSession() =
        exercise(Engine.Gecko) { page ->
            page.access.attach(View(context)) { it == address }
            page.lifecycle(true, true)
            page.started()
            page.committed(address, true)
            page.finished(true)
            val session = GeckoSession()
            val policy = GeckoDevicePolicy(page) { it === session }
            val camera = source("camera", "videoinput")
            val audio = source("microphone", "audioinput")
            val screen = source("screen", "videoinput")
            val other = source("audioCapture", "audioinput")
            var rejected = 0
            var granted = 0
            val answer =
                object : PermissionDelegate.MediaCallback {
                    override fun grant(video: MediaSource?, microphone: MediaSource?) {
                        assertSame(camera, video)
                        assertSame(audio, microphone)
                        granted++
                    }

                    override fun reject() {
                        rejected++
                    }
                }
            fun ask(
                sessionForRequest: GeckoSession = session,
                url: String = address,
                video: MediaSource = camera,
                mic: MediaSource = audio,
            ) {
                policy.onMediaPermissionRequest(
                    sessionForRequest,
                    url,
                    arrayOf(video),
                    arrayOf(mic),
                    answer,
                )
            }
            ask()
            listen(page)
            ask(GeckoSession())
            ask(url = "$origin/frame")
            ask(video = screen)
            ask(mic = other)
            assertEquals(5, rejected)
            assertNull(media.request)
            ask()
            assertTrue(page.reviewingDevices)
            assertEquals(0, granted)
            media.answer(requireNotNull(media.request), true)
            ask()
            assertEquals(1, granted)
            assertEquals(6, rejected)
            val record =
                RecordingDevice::class
                    .java
                    .getDeclaredConstructor(GeckoBundle::class.java)
                    .apply { isAccessible = true }
                    .newInstance(
                        GeckoBundle().apply {
                            putString("type", "camera")
                            putString("status", "recording")
                        }
                    )
            policy.onRecordingStatusChanged(session, arrayOf(record))
            assertEquals(DeviceInput.Camera, media.grant?.recording)
            policy.onRecordingStatusChanged(session, emptyArray())
            assertNull(media.grant)
        }

    private class Request(val site: String, vararg val resourcesRequested: String) :
        PermissionRequest() {
        var granted = emptyList<String>()
        var refused = 0

        override fun getOrigin(): Uri = Uri.parse(site)

        override fun getResources(): Array<String> = resourcesRequested.toList().toTypedArray()

        override fun grant(resources: Array<out String>) {
            granted = resources.toList()
        }

        override fun deny() {
            refused++
        }
    }

    @Test
    fun webViewCannotAddResourcesOrReuseACancelledRequest() =
        exercise(Engine.Chromium) { page ->
            val engine = ChromiumPage(page, Dispatchers.Unconfined) { _, _ -> ServiceWorkerController.getInstance() }
            page.driver = engine
            val native = engine.attach(context) as WebView
            context.setContentView(native)
            native.loadUrl(address)
            page.lifecycle(true, true)
            native.webViewClient.onPageStarted(native, address, null)
            native.webViewClient.onPageCommitVisible(native, address)
            native.webViewClient.onPageFinished(native, address)
            val chrome = requireNotNull(native.webChromeClient)
            val video = PermissionRequest.RESOURCE_VIDEO_CAPTURE
            val mic = PermissionRequest.RESOURCE_AUDIO_CAPTURE
            listen(page)
            for (rejected in
                listOf(
                    Request(origin, mic, PermissionRequest.RESOURCE_MIDI_SYSEX),
                    Request(origin, video, "unrecognized"),
                    Request(origin, video, video),
                    Request("https://lake.example", video),
                    Request("https://other.invalid", video),
                    Request(origin),
                )) {
                chrome.onPermissionRequest(rejected)
                assertEquals(1, rejected.refused)
                assertTrue(rejected.granted.isEmpty())
            }
            val cancelled = Request(origin, video)
            chrome.onPermissionRequest(cancelled)
            val old = requireNotNull(media.request)
            chrome.onPermissionRequestCanceled(cancelled)
            media.answer(old, true)
            assertTrue(cancelled.granted.isEmpty())
            assertEquals(0, cancelled.refused)
            assertNull(media.grant)
            listen(page)
            val request = Request(origin, mic)
            chrome.onPermissionRequest(request)
            chrome.onPermissionRequestCanceled(cancelled)
            val review = requireNotNull(media.request)
            assertEquals(DeviceInput.Microphone, review.devices)
            media.answer(review, true)
            media.answer(review, false)
            assertEquals(listOf(mic), request.granted)
            assertEquals(0, request.refused)
            assertSame(page, media.grant?.page)
            engine.close()
            assertNull(media.grant)
        }
}
