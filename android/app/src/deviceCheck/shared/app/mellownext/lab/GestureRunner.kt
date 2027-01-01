package app.mellownext.lab

import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.LinearLayout
import androidx.webkit.WebViewFeature
import kotlinx.coroutines.*

internal fun canCheckGestures() =
    canCheck(Engine.Chromium) &&
        WebViewFeature.isFeatureSupported(WebViewFeature.JS_INJECTION_IN_FRAME_AND_WORLD)

internal suspend fun checkGestures(frame: FrameLayout, progress: (GestureStage) -> Unit = {}) =
    withCheckSession(frame) { origin, app ->
        check(canCheckGestures())
        val row =
            withContext(Dispatchers.IO) {
                val probe = origin.linkedPage()
                val opened = origin.openUrl("", probe.url)
                origin.sidebar().rows.single { it.id == opened.id && it.url == probe.url }
            }
        val stores = app.comparisons
        stores.reap()
        val sites = stores.open()
        val pair =
            try {
                MobileComparison(
                    row,
                    Engine.Chromium,
                    sites,
                    { stores.retire(it) },
                    filter = { PageFilter(app.filters.connect(origin)) },
                )
            } catch (e: Throwable) {
                stores.retire(sites)
                throw e
            }
        val actions = MobileActions(extension = { app.blocker })
        val panes = mutableListOf<ComparisonView>()
        val layout = LinearLayout(frame.context).apply { orientation = LinearLayout.HORIZONTAL }
        try {
            frame.addView(layout)
            pair.pages.forEachIndexed { index, page ->
                val driver = actions.factory(page)
                page.driver = driver
                val view = ComparisonView(frame.context, pair, index, driver)
                panes += view
                layout.addView(
                    view,
                    LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1f),
                )
                page.lifecycle(true, index == pair.leader)
            }
            val window = (frame.context as android.app.Activity).window
            GestureTrial(
                    pair,
                    panes,
                    progress,
                    { checkGestureFrames(pair, window) },
                    { target ->
                        layout.layoutParams =
                            layout.layoutParams.apply {
                                height = target ?: ViewGroup.LayoutParams.MATCH_PARENT
                            }
                    },
                )
                .run()
        } finally {
            try {
                for (view in panes) {
                    layout.removeView(view)
                    view.release()
                }
            } finally {
                frame.removeView(layout)
                pair.close()
            }
        }
    }
