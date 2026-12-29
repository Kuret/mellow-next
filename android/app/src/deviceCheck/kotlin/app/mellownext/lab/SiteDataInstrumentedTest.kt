package app.mellownext.lab

import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import kotlinx.coroutines.runBlocking
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

/** Real renderers with an in-app, loopback-only origin. No profile import or sync. */
@RunWith(AndroidJUnit4::class)
class SiteDataInstrumentedTest {
    @Test fun geckoSessions() = exercise(Engine.Gecko)

    @Test fun webViewProfiles() = exercise(Engine.Chromium)

    private fun exercise(engine: Engine) {
        ActivityScenario.launch(ComponentActivity::class.java).use { scenario ->
            lateinit var frame: FrameLayout
            var available = false
            scenario.onActivity { activity ->
                available = canCheck(engine)
                frame = FrameLayout(activity)
                activity.setContentView(frame)
            }
            assumeTrue(available)
            runBlocking { checkSiteData(frame, engine) }
        }
    }
}
