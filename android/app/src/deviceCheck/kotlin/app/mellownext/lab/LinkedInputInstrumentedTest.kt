package app.mellownext.lab

import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class LinkedInputInstrumentedTest {
    @Test
    fun eachEngineCanLeadTheComparison() {
        ActivityScenario.launch(ComponentActivity::class.java).use { scenario ->
            lateinit var frame: FrameLayout
            var available = false
            scenario.onActivity { activity ->
                available = canCheckGestures()
                frame = FrameLayout(activity)
                activity.setContentView(frame)
            }
            assumeTrue(available)
            val stages = mutableListOf<GestureStage>()
            runBlocking { checkGestures(frame) { stages += it } }
            assertEquals(GestureStage.entries, stages)
            scenario.onActivity { assertEquals(0, frame.childCount) }
        }
    }
}
