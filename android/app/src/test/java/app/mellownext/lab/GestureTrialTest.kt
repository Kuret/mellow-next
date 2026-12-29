package app.mellownext.lab

import android.view.MotionEvent
import android.view.View.MeasureSpec
import app.mellownext.core.Session
import java.util.UUID
import kotlinx.coroutines.*
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

/** Native views receive only actions approved by the Rust comparison engine. */
@RunWith(BrowserTestRunner::class)
@Config(application = StorageTestApplication::class, sdk = [35])
class GestureTrialTest {
    @get:Rule val folder = TemporaryFolder()

    private enum class Fault {
        None,
        LostTap,
        NoDimensions,
        FrozenViewport,
        FailedRestore,
        DoubleTap,
        Stuck,
        IgnoredGuard,
        FieldTouch,
        MissingToggle,
        WrongTogglePane,
        ToggleTouch,
        MissingSample,
        DuplicateSample,
        Capture,
        Navigation,
        Cancel,
    }

    private fun exercise(fault: Fault) = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val probe = core.linkedPage()
            core.openUrl("", probe.url)
            val row = core.sidebar().rows.single()
            assertTrue(row.url.endsWith("/linked"))
            val sites = MobileSites(UUID.randomUUID().toString(), testing = true)
            var now = 10L
            val pair = MobileComparison(row, Engine.Chromium, sites, {}, { now })
            val engines = List(2) { TestComparisonEngine() }
            val stages = mutableListOf<GestureStage>()
            val led = mutableListOf<Int>()
            val samples = IntArray(2)
            val widths = listOf(160, 280)
            var height = 180
            var restored = false
            val views = engines.mapIndexed { i, engine ->
                val page = pair.pages[i]
                page.driver = engine
                page.started()
                page.committed(row.url, true)
                page.finished(true)
                val channel = checkNotNull(page.comparison)
                channel.connect(engine) { json ->
                    val question = JSONObject(json)
                    if (question.optString("purpose") == "Viewport") {
                        if (i == 1 && fault == Fault.NoDimensions) return@connect
                        val id = question.getString("id")
                        val scale = i + 1
                        val reported =
                            when {
                                i == 1 && fault == Fault.FrozenViewport -> 180
                                i == 0 && fault == Fault.FailedRestore && restored -> 120
                                else -> height
                            }
                        channel.receive(
                            engine,
                            """{"id":"$id","viewport":{"width":${widths[i] / scale},"height":${reported / scale}}}""",
                        )
                        return@connect
                    }
                    val at = question.getJSONObject("at")
                    val purpose = question.getString("purpose")
                    val sample = purpose == "SampleField" || purpose == "InsertSample"
                    if (sample) {
                        assertTrue(at.getInt("x") > 39000)
                        assertEquals(GestureStage.Sample, stages.last())
                        if (purpose == "InsertSample") samples[i]++
                    }
                    val field = !sample && at.getInt("x") > 39000
                    if (field) led.add(i)
                    val result =
                        when {
                            field && fault != Fault.IgnoredGuard -> """{"Err":"Sensitive"}"""
                            stages.lastOrNull() == GestureStage.Toggle &&
                                fault != Fault.MissingToggle &&
                                (i != pair.leader || fault == Fault.WrongTogglePane) ->
                                """{"Err":"Control"}"""
                            else ->
                                """{"Ok":{"at":$at,"target":{"page":[1,2],"node":[3,4],"focus":[5,6],"within":$at,"offset":0}}}"""
                        }
                    channel.receive(engine, """{"id":${question.getLong("id")},"result":$result}""")
                }
                ComparisonView(RuntimeEnvironment.getApplication(), pair, i, engine).apply {
                    fun exact(size: Int) = MeasureSpec.makeMeasureSpec(size, MeasureSpec.EXACTLY)
                    measure(exact(widths[i]), exact(180))
                    layout(0, 0, widths[i], 180)
                }
            }
            try {
                GestureTrial(
                        pair,
                        views,
                        { stages += it },
                        { fault != Fault.Capture && pair.canInspect },
                        { target ->
                            restored = target == null
                            height = target ?: 180
                            for ((i, view) in views.withIndex()) {
                                fun exact(n: Int) =
                                    MeasureSpec.makeMeasureSpec(n, MeasureSpec.EXACTLY)
                                view.measure(exact(widths[i]), exact(height))
                                view.layout(0, 0, widths[i], height)
                            }
                        },
                    ) { elapsed ->
                        now += elapsed
                        engines.forEachIndexed { i, engine ->
                            val up = engine.touches.filter { it.first == MotionEvent.ACTION_UP }
                            var taps = up.count { it.second < widths[i] * .4 }
                            val scrolled = up.size == 2 || up.size == 3
                            var edge = if (scrolled) "bottom" else "top"
                            var field = up.any { it.second > widths[i] * .65 }
                            if (i == 1)
                                when (fault) {
                                    Fault.LostTap -> taps = 0
                                    Fault.DoubleTap -> taps *= 2
                                    Fault.Stuck -> edge = "top"
                                    Fault.FieldTouch -> if (led.isNotEmpty()) field = true
                                    Fault.Navigation ->
                                        if (up.isNotEmpty())
                                            pair.pages[i].committed("https://example.test/", true)
                                    Fault.Cancel -> throw CancellationException()
                                    else -> Unit
                                }
                            pair.pages[i].named(
                                row.url,
                                when {
                                    field -> "Field touched"
                                    i == 0 &&
                                        fault == Fault.ToggleTouch &&
                                        stages.lastOrNull() == GestureStage.Toggle ->
                                        "Button touched"
                                    samples[i] > 1 ||
                                        (samples[i] == 1 &&
                                            i == 0 &&
                                            fault == Fault.DuplicateSample) -> "Wrong sample"
                                    samples[i] == 1 && (i == 0 || fault != Fault.MissingSample) ->
                                        "Sample inserted"
                                    else -> "Linked $taps $edge"
                                },
                            )
                        }
                    }
                    .run()
                assertEquals(GestureStage.entries, stages)
                assertTrue(restored)
                assertTrue(views.all { it.height == 180 })
                assertEquals(listOf(0, 1), led)
                assertArrayEquals(intArrayOf(1, 1), samples)
                for ((i, engine) in engines.withIndex()) {
                    val presses = engine.touches.filter { it.first == MotionEvent.ACTION_DOWN }
                    assertEquals(4, presses.size)
                    assertTrue(presses.all { it.second < widths[i] * .65 })
                    assertTrue(engine.keys.isEmpty())
                }
                assertEquals(row, core.sidebar().rows.single())
            } finally {
                views.forEach { it.release() }
                pair.close()
                assertTrue(engines.all { it.released && it.closed })
            }
        }
    }

    @Test fun bothLeadersSendOneTapAndOneSwipe() = exercise(Fault.None)

    @Test
    fun missingOrDuplicateEventsCannotPass() {
        for ((fault, issue) in
            listOf(
                Fault.LostTap to GestureIssue.Tap,
                Fault.NoDimensions to GestureIssue.Viewport,
                Fault.FrozenViewport to GestureIssue.Viewport,
                Fault.FailedRestore to GestureIssue.Viewport,
                Fault.DoubleTap to GestureIssue.Tap,
                Fault.Stuck to GestureIssue.Scroll,
                Fault.IgnoredGuard to GestureIssue.Guard,
                Fault.FieldTouch to GestureIssue.Guard,
                Fault.MissingToggle to GestureIssue.Toggle,
                Fault.WrongTogglePane to GestureIssue.Toggle,
                Fault.ToggleTouch to GestureIssue.Toggle,
                Fault.MissingSample to GestureIssue.Sample,
                Fault.DuplicateSample to GestureIssue.Sample,
                Fault.Capture to GestureIssue.Frames,
                Fault.Navigation to GestureIssue.Page,
            )) {
            val result = assertThrows(GestureFailure::class.java) { exercise(fault) }
            assertEquals(fault.name, issue, result.issue)
        }
    }

    @Test
    fun stoppingTheCheckClosesBothViews() {
        assertThrows(CancellationException::class.java) { exercise(Fault.Cancel) }
    }
}
