package app.mellownext.lab

import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Build
import android.os.Handler
import android.os.Looper

/**
 * Tells the list manager what the current connection is like. It waits longer on a metered one.
 * While the browser is away it hears that there is no connection, so it starts no download in the
 * background.
 */
internal class FilterNetwork(private val changed: (metered: Boolean, online: Boolean) -> Unit) {
    private var manager: ConnectivityManager? = null
    private var registration: ConnectivityManager.NetworkCallback? = null
    private var current: Network? = null

    fun start(service: ConnectivityManager?) {
        if (service == null || registration != null) return
        val listener =
            object : ConnectivityManager.NetworkCallback() {
                override fun onCapabilitiesChanged(network: Network, found: NetworkCapabilities) {
                    if (registration !== this) return
                    current = network
                    changed(found.metered, found.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET))
                }

                override fun onLost(network: Network) {
                    if (registration === this && current == network) changed(true, false)
                }
            }
        try {
            registration = listener
            manager = service
            service.registerDefaultNetworkCallback(listener, Handler(Looper.getMainLooper()))
        } catch (_: RuntimeException) {
            // "Update now" still works. Automatic updates wait for the next start.
            registration = null
            changed(true, false)
        }
    }

    fun stop() {
        val listener = registration ?: return
        registration = null
        current = null
        runCatching { manager?.unregisterNetworkCallback(listener) }
        manager = null
        changed(true, false)
    }
}

internal val NetworkCapabilities.metered: Boolean
    get() =
        !hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) &&
            !(Build.VERSION.SDK_INT >= 30 &&
                hasCapability(NetworkCapabilities.NET_CAPABILITY_TEMPORARILY_NOT_METERED))
