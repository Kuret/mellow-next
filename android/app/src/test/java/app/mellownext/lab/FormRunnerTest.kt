package app.mellownext.lab

import app.mellownext.core.FormStatus
import app.mellownext.core.Session
import java.net.HttpURLConnection
import java.net.Proxy
import java.net.URI
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class FormRunnerTest {
    @get:Rule val folder = TemporaryFolder()

    // Exercise the HTTP redirects, native write queue and shared model with
    // controlled engine callbacks. Only the checks APK uses a real renderer.
    @Test
    fun onlyTheLinkAfterTheReceiptCanChangeTheSharedAddress() = runBlocking {
        for (engine in Engine.entries) {
            for (leak in listOf(false, true)) {
                val records = StorageRecords(folder.newFolder())
                Session.open(folder.newFolder().path, null).use { session ->
                    val result =
                        checkVisit(session, engine, false, records, Session::formPage) {
                            state,
                            tab,
                            id,
                            first ->
                            val entry = URI(first.url)
                            assertEquals("127.0.0.1", entry.host)
                            suspend fun observe(): FormStatus {
                                state.drain()
                                return session.formProgress(id, first, tab.url, !tab.localResult)
                            }
                            fun load(step: String, destination: String, share: Boolean) {
                                tab.started()
                                val request =
                                    entry.resolve(step).toURL().openConnection(Proxy.NO_PROXY)
                                        as HttpURLConnection
                                try {
                                    request.connectTimeout = 2_500
                                    request.readTimeout = 2_500
                                    if (step == "send") {
                                        request.requestMethod = "POST"
                                        request.doOutput = true
                                        request.outputStream.use {}
                                    }
                                    assertEquals(200, request.responseCode)
                                    assertEquals(entry.resolve(destination), request.url.toURI())
                                    tab.committed(request.url.toString(), share)
                                    tab.finished(true)
                                } finally {
                                    request.disconnect()
                                }
                            }
                            load("entry", "entry", true)
                            assertEquals(FormStatus.SUBMITTING, observe())
                            load("send", "receipt", false)
                            assertEquals(FormStatus.REVIEWING, observe())
                            load("receipt", "receipt", false)
                            assertEquals(FormStatus.REVIEWING, observe())
                            assertEquals(first, session.currentVisit(first.id))
                            tab.committed(
                                entry.resolve("review").toString(),
                                false,
                                sameDocument = true,
                            )
                            if (leak) {
                                session.navigate(first.id, first.navigationId, tab.url)
                                return@checkVisit observe()
                            }
                            assertEquals(FormStatus.FOLLOWING, observe())
                            assertEquals(first, session.currentVisit(first.id))
                            load("link", "done", true)
                            assertEquals(FormStatus.HISTORY, observe())
                            load("review", "review", true)
                            assertEquals(FormStatus.HISTORY, observe())
                            load("done", "done", true)
                            assertEquals(FormStatus.HISTORY, observe())
                            val link = session.currentVisit(first.id)
                            load("review", "review", false)
                            assertEquals(FormStatus.HISTORY, observe())
                            tab.committed(
                                entry.resolve("restored").toString(),
                                false,
                                sameDocument = true,
                            )
                            assertEquals(FormStatus.HISTORY, observe())
                            assertEquals(link, session.currentVisit(first.id))
                            load("done", "done", true)
                            assertEquals(FormStatus.HISTORY, observe())
                            // The visit can commit before the engine offers it for sharing.
                            val forward = session.currentVisit(first.id)
                            load("review", "review", false)
                            assertEquals(FormStatus.FORWARD_UNCONFIRMED, observe())
                            assertEquals(forward, session.currentVisit(first.id))
                            load("review", "review", true)
                            val result = observe()
                            assertEquals(tab.url, session.currentVisit(first.id)?.url)
                            result
                        }
                    assertEquals(if (leak) FormStatus.SHARED_RESULT else FormStatus.PASSED, result)
                }
            }
        }
    }
}
