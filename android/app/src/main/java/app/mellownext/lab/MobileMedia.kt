package app.mellownext.lab

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.os.SystemClock
import androidx.compose.runtime.*
import app.mellownext.core.siteOrigin

internal enum class DeviceInput(val camera: Boolean, val microphone: Boolean) {
    Camera(true, false),
    Microphone(false, true),
    Both(true, true);

    val permissions: List<String>
        get() = buildList {
            if (camera) add(Manifest.permission.CAMERA)
            if (microphone) add(Manifest.permission.RECORD_AUDIO)
        }

    fun includes(other: DeviceInput) =
        (!other.camera || camera) && (!other.microphone || microphone)

    fun available(context: Context) = permissions.all {
        context.checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED
    }

    companion object {
        fun requested(video: Boolean, audio: Boolean) =
            when {
                video && audio -> Both
                video -> Camera
                audio -> Microphone
                else -> null
            }
    }
}

// These objects and the native callback stay on the main thread. A response
// is valid only for the exact document, native view and permission attempt.
internal class DeviceReview(
    val tab: MobileTab,
    val site: PageTicket,
    val devices: DeviceInput,
    val until: Long,
) {
    var gesture: Long? = null
}

internal class SiteDeviceRequest(
    val review: DeviceReview,
    val devices: DeviceInput,
    val until: Long,
    val key: Any,
    val reply: (Boolean) -> Unit,
)

internal class DeviceGrant(val page: MobileTab, val origin: String, val devices: DeviceInput) {
    var recording by mutableStateOf<DeviceInput?>(null)
        internal set
}

internal class MobileMedia(private val clock: () -> Long = SystemClock::elapsedRealtime) {
    var listening by mutableStateOf<DeviceReview?>(null)
        private set

    var request by mutableStateOf<SiteDeviceRequest?>(null)
        private set

    var grant by mutableStateOf<DeviceGrant?>(null)
        private set

    private fun eligible(page: MobileTab, ticket: PageTicket) =
        grant == null &&
            page.media === this &&
            page.comparison == null &&
            page.access.current === ticket &&
            ticket.origin.length <= 120 &&
            ticket.origin.startsWith("https://") &&
            page.links.current == null &&
            page.fullscreen == null &&
            page.questions.current == null &&
            page.uploads.current == null &&
            page.downloads?.active == null

    private fun permitted(page: MobileTab, devices: DeviceInput) =
        page.access.screen?.context?.let { devices.available(it) } == true

    fun listen(page: MobileTab, ticket: PageTicket, devices: DeviceInput): Boolean {
        if (
            listening != null ||
                request != null ||
                !eligible(page, ticket) ||
                !permitted(page, devices)
        )
            return false
        listening = DeviceReview(page, ticket, devices, clock() + 60_000)
        return true
    }

    fun gesture(page: MobileTab) {
        val review = listening ?: return
        if (review.tab === page && page.focused && eligible(page, review.site))
            review.gesture = clock()
    }

    // GeckoView may ask the most recent session to enumerate system devices
    // on behalf of some other session. Never launch an Android dialog here.
    // Origin approval is a separate, mandatory step below.
    fun canEnumerate(page: MobileTab, permissions: Array<out String>?): Boolean {
        val review = listening ?: return false
        val at = review.gesture ?: return false
        return review.tab === page &&
            page.focused &&
            eligible(page, review.site) &&
            clock() < review.until &&
            clock() - at in 0L until 3000L &&
            !permissions.isNullOrEmpty() &&
            permissions.all { it in review.devices.permissions } &&
            permitted(page, review.devices)
    }

    fun offer(
        page: MobileTab,
        origin: String,
        devices: DeviceInput,
        key: Any,
        reply: (Boolean) -> Unit,
    ): Boolean {
        val review = listening ?: return false
        val at = review.gesture ?: return false
        val now = clock()
        if (
            review.tab !== page ||
                !page.focused ||
                !eligible(page, review.site) ||
                siteOrigin(origin) != review.site.origin ||
                now >= review.until ||
                now - at !in 0L until 3000L ||
                !review.devices.includes(devices) ||
                !permitted(page, devices)
        )
            return false
        listening = null
        request = SiteDeviceRequest(review, devices, now + 30_000, key, reply)
        return true
    }

    fun answer(prompt: SiteDeviceRequest, approve: Boolean) {
        if (request !== prompt) return
        request = null
        val review = prompt.review
        val page = review.tab
        val allowed =
            approve &&
                page.focused &&
                clock() < prompt.until &&
                eligible(page, review.site) &&
                permitted(page, prompt.devices)
        if (allowed) grant = DeviceGrant(page, review.site.origin, prompt.devices)
        prompt.reply(allowed)
    }

    fun withdrawn(key: Any) {
        if (request?.key === key) request = null
    }

    fun cancel(page: MobileTab) {
        if (listening?.tab === page) listening = null
        request?.let { if (it.review.tab === page) answer(it, false) }
    }

    fun endReview(review: DeviceReview) {
        if (listening === review) listening = null
    }

    fun recording(page: MobileTab, devices: DeviceInput?) {
        val live = grant ?: return
        if (live.page !== page || page.engine != Engine.Gecko) return
        if (devices != null) live.recording = devices else if (live.recording != null) grant = null
    }

    fun closed(page: MobileTab) {
        cancel(page)
        if (grant?.page === page) grant = null
    }
}
