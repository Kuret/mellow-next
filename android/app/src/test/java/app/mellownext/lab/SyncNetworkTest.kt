package app.mellownext.lab

import android.net.ConnectivityManager
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowNetwork

@RunWith(BrowserTestRunner::class)
@Config(application = StorageTestApplication::class, sdk = [35])
class SyncNetworkTest {
    @Test
    fun followsTheDefaultNetworkAcrossSleepWithoutActingOnRetiredCallbacks() {
        val service =
            checkNotNull(
                RuntimeEnvironment.getApplication()
                    .getSystemService(ConnectivityManager::class.java)
            )
        val manager = shadowOf(service)
        val before = manager.networkCallbacks.toSet()
        val wifi = ShadowNetwork.newInstance(210)
        val mobile = ShadowNetwork.newInstance(211)
        val vpn = ShadowNetwork.newInstance(212)
        var changes = 0
        val monitor = SyncNetwork { changes++ }
        monitor.start(null)
        monitor.start(service)
        monitor.start(service)
        val first = (manager.networkCallbacks - before).single()
        service.activeNetwork?.let { first.onAvailable(it) }
        assertEquals(0, changes)
        first.onAvailable(wifi)
        first.onAvailable(wifi)
        assertEquals(1, changes)
        first.onAvailable(mobile)
        first.onLost(wifi)
        first.onAvailable(mobile)
        assertEquals(2, changes)
        first.onLost(mobile)
        first.onAvailable(mobile)
        assertEquals(3, changes)
        monitor.stop()
        monitor.stop()
        assertEquals(before, manager.networkCallbacks)
        first.onAvailable(vpn)
        monitor.start(service)
        val current = (manager.networkCallbacks - before).single()
        current.onAvailable(mobile)
        first.onLost(mobile)
        current.onAvailable(mobile)
        assertEquals(3, changes)
        current.onAvailable(vpn)
        assertEquals(4, changes)
        monitor.stop()
        assertEquals(before, manager.networkCallbacks)
    }
}
