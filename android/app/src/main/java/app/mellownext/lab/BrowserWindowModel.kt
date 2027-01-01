package app.mellownext.lab

import android.net.Uri
import androidx.compose.runtime.*
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.webkit.WebViewFeature
import app.mellownext.core.DeviceLink
import app.mellownext.core.LabException
import app.mellownext.core.LinkCommand
import app.mellownext.core.LinkStep
import app.mellownext.core.SyncDevice
import kotlinx.coroutines.*

/**
 * Own the ordinary and isolated renderers for the lifetime of the browser window. No Activity,
 * dialog or Compose callback belongs here. Protected sessions and incoming Previews have their own,
 * shorter lifetimes.
 */
internal class BrowserWindowModel(
    private val profiles: BrowserProfiles,
    private val filters: Filters? = null,
) : ViewModel() {
    var partitions by mutableStateOf<BrowserPartitions?>(null)
        private set

    var failure by mutableStateOf<String?>(null)
    var busy by mutableStateOf(false)
        private set

    var welcome by mutableStateOf(false)
    var link by mutableStateOf<DeviceLink?>(null)
        private set

    var devices by mutableStateOf<List<SyncDevice>?>(null)
        private set

    var deviceError by mutableStateOf<String?>(null)
        private set

    var deviceNotice by mutableStateOf<String?>(null)
        private set

    var linkError by mutableStateOf<String?>(null)
        private set

    private fun namedWebViews() = runCatching {
        WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)
    }
        .getOrDefault(false)

    fun connect(pair: Boolean = false, uri: Uri? = null) {
        if (busy || (!pair && partitions != null)) return
        busy = true
        viewModelScope.launch {
            val chromium = namedWebViews()
            if (pair && partitions?.let { !ready(it) } == true) {
                busy = false
                welcome = false
                return@launch
            }
            profiles.edits.awaitFinished()
            val result =
                withContext(Dispatchers.IO) {
                    runCatching {
                        val core = if (pair) profiles.pair(uri) else profiles.open()
                        BrowserState(core, profiles = chromium) to
                            (core.hasTrial() && !profiles.localOnly)
                    }
                }
            result
                .onSuccess { (next, join) ->
                    install(next, join)
                }
                .onFailure {
                    failure =
                        when {
                            !pair -> "Couldn’t open this browser profile."
                            uri != null -> "Couldn’t import the selected device profile."
                            else ->
                                "Couldn’t join the test. Check that Tailscale is connected and try again."
                        }
                }
            busy = false
        }
    }

    private fun install(next: BrowserState, join: Boolean) {
        val old = partitions
        if (old != null && old.root.core !== next.core) {
            if (old.root.hasLocalEdits || old.hasParkedEdits()) {
                next.close()
                profiles.release(next.core)
                link = null
                welcome = false
                failure = "Save your edits and restart to finish switching profiles."
                return
            }
            profiles.replace(old.root.core, next.core)
        }
        link = null
        linkError = null
        devices = null
        deviceError = null
        deviceNotice = null
        next.profileEdits = profiles.edits
        partitions = BrowserPartitions(next, viewModelScope, filters)
        welcome = join
        old?.let(::release)
    }

    private suspend fun ready(window: BrowserPartitions): Boolean {
        if (window.prepareSwitch() && window === partitions) return true
        failure =
            "Finish downloads, save your edits and close recovery copies before switching profiles."
        return false
    }

    fun switchProfile() {
        val window = partitions ?: return
        if (busy || window.current !== window.root || !window.root.core.canSwitchProfile()) return
        window.root.dismiss()
        busy = true
        val chromium = namedWebViews()
        viewModelScope.launch {
            try {
                if (!ready(window)) return@launch
                val next =
                    withContext(Dispatchers.IO) {
                        BrowserState(window.root.core.switchProfile(), profiles = chromium)
                    }
                install(next, false)
                next.message =
                    if (next.side.paired) "Using synced tabs."
                    else "Using local tabs. Sync is paused."
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                failure = "Couldn’t open the other profile. Try again."
            } finally {
                busy = false
            }
        }
    }

    private fun canLink(window: BrowserPartitions): Boolean {
        if (window.current !== window.root || window.root.side.locked || busy) return false
        if (!window.root.side.paired && (window.hasParkedEdits() || window.root.hasLocalEdits)) {
            failure = "Save your edits and close recovery copies before linking this device."
            return false
        }
        return true
    }

    fun closeDevices() {
        if (busy) return
        devices = null
        deviceError = null
        deviceNotice = null
    }

    fun manageDevices(remove: SyncDevice? = null) {
        val window = partitions ?: return
        if (!canLink(window) || !window.root.side.paired || link != null) return
        if (remove != null && (remove.current || devices?.contains(remove) != true)) return
        val core = window.root.core
        window.root.dismiss()
        busy = true
        devices = emptyList()
        deviceError = null
        deviceNotice = null
        viewModelScope.launch {
            try {
                if (remove != null) {
                    withContext(Dispatchers.IO) { core.removeLinkedDevice(remove) }
                    deviceNotice =
                        if (remove.recovery) "Recovery code removed."
                        else "Device removed. Remaining devices will use new sync keys."
                }
                val rows = withContext(Dispatchers.IO) { core.linkedDevices() }
                if (window === partitions && !window.root.side.locked) devices = rows
                else devices = null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                deviceError =
                    (e as? LabException)?.message ?: "Couldn’t load linked devices. Try again."
            } finally {
                busy = false
            }
        }
    }

    fun openLink(backup: Boolean = false, changeServer: Boolean = false) {
        val window = partitions ?: return
        if (!canLink(window)) return
        linkError = null
        window.root.dismiss()
        link =
            runCatching { window.root.core.deviceLink() }
                .getOrNull()
                ?.takeUnless { it.step == LinkStep.UNAVAILABLE }
        if (changeServer) {
            link
                ?.takeIf { it.canChangeServer }
                ?.let { changeLink(it, LinkCommand.CHANGE_SERVER, "") }
        } else if (backup)
            link
                ?.takeIf { it.step == LinkStep.LINKED }
                ?.let { changeLink(it, LinkCommand.BACKUP, "") }
    }

    fun dismissLink() {
        if (!busy) {
            link = null
            linkError = null
        }
    }

    suspend fun watchLink(page: DeviceLink) {
        val window = partitions ?: return
        when (page.step) {
            LinkStep.SHARE,
            LinkStep.VERIFY,
            LinkStep.SENT -> Unit
            else -> return
        }
        fun waiting() =
            page === link &&
                !busy &&
                linkError == null &&
                window === partitions &&
                window.current === window.root &&
                !window.root.side.locked

        var seconds = 3L
        repeat(120) {
            delay(seconds * 1000)
            if (!waiting()) return
            val progress =
                try {
                    withContext(Dispatchers.IO) { window.root.core.linkReady(page.id, page.step) }
                } catch (e: LabException) {
                    if (e !is LabException.LinkOffline && e !is LabException.LinkBusy) return
                    seconds = (seconds * 2).coerceAtMost(30L)
                    return@repeat
                }
            if (progress) {
                currentCoroutineContext().ensureActive()
                if (waiting()) changeLink(page, LinkCommand.NEXT, "")
                return
            }
            seconds = 5L
        }
    }

    fun changeLink(page: DeviceLink, action: LinkCommand, value: String) {
        val window = partitions ?: return
        if (page !== link || !canLink(window)) return
        val core = window.root.core
        val chromium = namedWebViews()
        busy = true
        linkError = null
        viewModelScope.launch {
            try {
                if (!window.root.side.paired && action == LinkCommand.NEXT && !ready(window))
                    return@launch
                val paired =
                    withContext(Dispatchers.IO) {
                        core.changeLink(page.id, action, value)?.let {
                            BrowserState(it, profiles = chromium)
                        }
                    }
                if (paired != null) {
                    install(paired, false)
                    paired.message = "Device connected."
                } else {
                    val updated = core.deviceLink()
                    when {
                        action == LinkCommand.CANCEL || updated.step == LinkStep.UNAVAILABLE ->
                            link = null
                        updated.step == LinkStep.LINKED -> {
                            link = null
                            if (action == LinkCommand.CONFIRM_SERVER)
                                window.root.message = "Server key updated."
                            else if (page.step != LinkStep.BACKUP_CODE)
                                window.root.message = "Device connected."
                        }
                        else -> link = updated
                    }
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                link =
                    runCatching { core.deviceLink() }
                        .getOrNull()
                        ?.takeUnless { it.step == LinkStep.UNAVAILABLE }
                val reason =
                    (e as? LabException)?.message ?: "Couldn’t update the device link. Try again."
                if (link == null) failure = reason else linkError = reason
            } finally {
                busy = false
            }
        }
    }

    fun openIsolated(id: String?, title: String) {
        val window = partitions ?: return
        if (busy || window.current.separate) return
        busy = true
        viewModelScope.launch {
            try {
                window.open(id, title, namedWebViews())
            } catch (e: CancellationException) {
                throw e
            } catch (e: LabException) {
                failure = e.message ?: "Couldn’t open this Space."
            } catch (_: Exception) {
                failure = "Couldn’t open this Space."
            } finally {
                busy = false
            }
        }
    }

    private fun release(window: BrowserPartitions) {
        window.close()
        profiles.release(window.root.core)
    }

    override fun onCleared() {
        partitions?.let { window ->
            window.root.finishEdits()
            release(window)
        }
        partitions = null
    }
}
