package app.mellownext.lab

import app.mellownext.core.webAddress
import org.mozilla.geckoview.GeckoSession
import org.mozilla.geckoview.GeckoSession.MediaDelegate
import org.mozilla.geckoview.GeckoSession.MediaDelegate.RecordingDevice
import org.mozilla.geckoview.GeckoSession.PermissionDelegate
import org.mozilla.geckoview.GeckoSession.PermissionDelegate.MediaSource

internal class GeckoDevicePolicy(
    private val page: MobileTab,
    private val current: (GeckoSession) -> Boolean,
) : PermissionDelegate, MediaDelegate {
    override fun onAndroidPermissionsRequest(
        session: GeckoSession,
        permissions: Array<out String>?,
        callback: PermissionDelegate.Callback,
    ) {
        page.comparison?.refuse()
        if (current(session) && page.media?.canEnumerate(page, permissions) == true)
            callback.grant()
        else callback.reject()
    }

    override fun onMediaPermissionRequest(
        session: GeckoSession,
        uri: String,
        video: Array<out MediaSource>?,
        audio: Array<out MediaSource>?,
        callback: PermissionDelegate.MediaCallback,
    ) {
        page.comparison?.refuse()
        val media = page.media
        if (
            media == null ||
                !current(session) ||
                webAddress(uri)?.url != page.url ||
                (video != null &&
                    (video.isEmpty() ||
                        video.any {
                            it.type != MediaSource.TYPE_VIDEO ||
                                it.source != MediaSource.SOURCE_CAMERA
                        })) ||
                (audio != null &&
                    (audio.isEmpty() ||
                        audio.any {
                            it.type != MediaSource.TYPE_AUDIO ||
                                it.source != MediaSource.SOURCE_MICROPHONE
                        }))
        ) {
            callback.reject()
            return
        }
        val camera = video?.first()
        val microphone = audio?.first()
        val devices = DeviceInput.requested(camera != null, microphone != null)
        val pending =
            devices != null &&
                media.offer(page, uri, devices, callback) { allowed ->
                    if (allowed && current(session)) callback.grant(camera, microphone)
                    else callback.reject()
                }
        if (!pending) callback.reject()
    }

    override fun onRecordingStatusChanged(
        session: GeckoSession,
        devices: Array<out RecordingDevice>,
    ) {
        if (!current(session)) return
        if (
            devices.any {
                it.type != RecordingDevice.Type.CAMERA && it.type != RecordingDevice.Type.MICROPHONE
            }
        )
            return
        fun active(type: Long) = devices.any {
            it.type == type && it.status != RecordingDevice.Status.INACTIVE
        }
        page.media?.recording(
            page,
            DeviceInput.requested(
                active(RecordingDevice.Type.CAMERA),
                active(RecordingDevice.Type.MICROPHONE),
            ),
        )
    }
}
