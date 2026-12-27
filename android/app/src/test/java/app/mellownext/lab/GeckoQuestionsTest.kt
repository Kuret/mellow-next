package app.mellownext.lab

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import app.mellownext.core.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.mozilla.gecko.util.GeckoBundle
import org.mozilla.geckoview.GeckoSession
import org.mozilla.geckoview.GeckoSession.PromptDelegate.*
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35])
class GeckoQuestionsTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun filePromptHasOnlyTheApprovedPaths() {
        val context: Context = ApplicationProvider.getApplicationContext()
        Session.open(folder.newFolder().path, null).use { core ->
            core.openUrl("", "https://lake.test:8443/path")
            val page =
                MobileTab(
                    core.sidebar().rows.single(),
                    Engine.Gecko,
                    { tab, action -> tab.document.action(core) },
                    { _, _ -> fail() },
                    MobileSites(core.mobileSiteId()),
                )
            try {
                page.lifecycle(true, true)
                page.committed(page.url, true)
                val session = GeckoSession()
                val engine =
                    GeckoQuestions(page, GeckoHeadings(context), context) { it === session }
                fun prompt(
                    type: Int = FilePrompt.Type.SINGLE,
                    capture: Int = FilePrompt.Capture.NONE,
                ): FilePrompt {
                    val constructor =
                        FilePrompt::class.java.declaredConstructors.single().apply {
                            isAccessible = true
                        }
                    return constructor.newInstance(
                        "mellow",
                        "Ignore this",
                        type,
                        capture,
                        null,
                        null,
                    ) as FilePrompt
                }
                assertNull(engine.onFilePrompt(session, prompt()))
                page.uploads.userGesture()
                assertNull(engine.onFilePrompt(session, prompt(FilePrompt.Type.FOLDER)))
                assertNull(engine.onFilePrompt(session, prompt(capture = FilePrompt.Capture.USER)))
                val request = prompt()
                assertNotNull(engine.onFilePrompt(session, request))
                val item = requireNotNull(page.uploads.current)
                assertEquals("https://lake.test:8443", item.origin)
                assertTrue(page.uploads.choose(item))
                assertTrue(
                    kotlinx.coroutines.runBlocking {
                        page.uploads.read(item, 1, { folder.newFolder() }) {
                            OpenedFile("Snow ☁.txt", 5, "proof".byteInputStream())
                        }
                    }
                )
                val file = item.copies!!.entries.single().file
                assertFalse(request.isComplete)
                assertTrue(page.uploads.share(item))
                assertTrue(request.isComplete)
                val field =
                    BasePrompt::class.java.getDeclaredField("mResult").apply { isAccessible = true }
                val result = field.get(request) as GeckoBundle
                assertEquals(file.absolutePath, result.getStringArray("files")!!.single())
                page.uploads.userGesture()
                val canceled = prompt(FilePrompt.Type.MULTIPLE)
                assertNotNull(engine.onFilePrompt(session, canceled))
                canceled.delegate!!.onPromptDismiss(canceled)
                assertNull(page.uploads.current)
                assertTrue(canceled.isComplete)
            } finally {
                page.destroy()
            }
        }
    }

    @Test
    fun callerMustBeAnExactLocalizedGeckoHeading() {
        val headings = GeckoHeadings(ApplicationProvider.getApplicationContext())
        val origin = "https://water.example"
        assertTrue(headings.matches("The page at $origin says:", origin))
        assertTrue(headings.matches("De pagina op $origin meldt:", origin))
        for (wrong in
            listOf(
                "https://water.example.evil.test",
                "http://water.example",
                "$origin:8443",
                "$origin/path",
                "$origin@evil.example",
            )) assertFalse(headings.matches("The page at $wrong says:", origin))
        assertFalse(headings.matches("This page says:", origin))
        assertFalse(headings.matches(null, origin))
        assertFalse(headings.matches("The page at $origin says: believe me", origin))
        assertFalse(headings.matches(origin, origin))
    }
}
