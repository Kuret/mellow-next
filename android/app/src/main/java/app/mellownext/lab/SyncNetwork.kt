package app.mellownext.lab

import android.net.ConnectivityManager
import android.net.Network
import android.os.Handler
import android.os.Looper

/**
 * Follow the system default, including VPNs. Never bind a browser or a site to a specific network.
 */
internal class SyncNetwork(private val changed: () -> Unit) {
    private var registration: ConnectivityManager.NetworkCallback? = null
    private var manager: ConnectivityManager? = null
    private var initialized = false
    private var current: Network? = null

    fun start(service: ConnectivityManager?) {
        if (service == null || registration != null) return
        val listener =
            object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    if (registration !== this || current == network) return
                    current = network
                    changed()
                }

                override fun onLost(network: Network) {
                    // Android may report loss of the previous network after a handoff.
                    if (registration === this && current == network) current = null
                }
            }
        try {
            // The first onAvailable also describes the already active network.
            // Remember the previous path across background/foreground transitions.
            if (!initialized) {
                current = service.activeNetwork
                initialized = true
            }
            registration = listener
            service.registerDefaultNetworkCallback(listener, Handler(Looper.getMainLooper()))
            manager = service
        } catch (_: RuntimeException) {
            // A restricted device or an exhausted callback quota must still
            // allow normal browsing and the transport's own reconnect loop.
            registration = null
        }
    }

    fun stop() {
        val listener = registration ?: return
        registration = null
        runCatching { manager?.unregisterNetworkCallback(listener) }
        manager = null
    }
}
