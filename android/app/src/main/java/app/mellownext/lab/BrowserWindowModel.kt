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
import kotlinx.coroutines.*

/**
 * Own the ordinary and isolated renderers for the lifetime of the browser window. No Activity,
 * dialog or Compose callback belongs here. Protected sessions and incoming Previews have their own,
 * shorter lifetimes.
 */
internal class BrowserWindowModel(private val profiles: BrowserProfiles) : ViewModel() {
    var partitions by mutableStateOf<BrowserPartitions?>(null)
        private set

    var failure by mutableStateOf<String?>(null)
    var busy by mutableStateOf(false)
        private set

    var welcome by mutableStateOf(false)
    var link by mutableStateOf<DeviceLink?>(null)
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
        link = null
        linkError = null
        partitions = BrowserPartitions(next, viewModelScope)
        welcome = join
        old?.let(::release)
    }

    private fun canLink(window: BrowserPartitions): Boolean {
        if (window.current !== window.root || window.root.side.locked || busy) return false
        if (
            !window.root.side.paired &&
                (window.hasParkedEdits() ||
                    window.root.tabs.values.any { it.edited || it.localResult || it.recovered })
        ) {
            failure = "Save your edits and close recovered copies before linking this device."
            return false
        }
        return true
    }

    fun openLink() {
        val window = partitions ?: return
        if (!canLink(window)) return
        linkError = null
        window.root.dismiss()
        link =
            runCatching { window.root.core.deviceLink() }
                .getOrNull()
                ?.takeUnless { it.step == LinkStep.UNAVAILABLE }
    }

    fun dismissLink() {
        if (!busy) {
            link = null
            linkError = null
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
                val paired =
                    withContext(Dispatchers.IO) {
                        profiles.changeLink(core, page, action, value)?.let {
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
        partitions?.let(::release)
        partitions = null
    }
}
