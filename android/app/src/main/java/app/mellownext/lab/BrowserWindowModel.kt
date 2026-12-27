package app.mellownext.lab

import android.net.Uri
import androidx.compose.runtime.*
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.webkit.WebViewFeature
import app.mellownext.core.LabException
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
                    val old = partitions
                    partitions = BrowserPartitions(next, viewModelScope)
                    welcome = join
                    old?.let(::release)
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
