package app.mellownext.lab

import java.io.ByteArrayInputStream
import java.io.File
import java.io.InputStream
import java.util.Base64
import kotlinx.coroutines.*
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** The extension as the contract describes it, without an engine. */
internal class FakeExtension(private val port: FilterPort) : FilterLink {
    val received = mutableListOf<JSONObject>()
    var answer: (JSONObject) -> Unit = {}
    var closed = false

    override fun close() {
        closed = true
    }

    override fun send(message: JSONObject) {
        received += message
        answer(message)
    }

    fun types() = received.map { it.getString("type") }

    fun last(type: String) = received.last { it.getString("type") == type }

    fun say(type: String, vararg fields: Pair<String, Any>) {
        val message = JSONObject().put("type", type)
        for ((name, value) in fields) message.put(name, value)
        port.receive(this, message)
    }

    fun start() {
        port.connect(this)
        say("hello", "version" to 1)
    }

    fun ready(context: String) =
        say("ready", "context" to context, "generation" to last("rules").getLong("generation"))

    fun bound(session: String, context: String) =
        say("tabReady", "session" to session, "context" to context)
}

internal object NoSink : FilterSink {
    override fun filtering(enabled: Boolean, blocked: Long, recent: List<FilterHit>) = Unit

    override fun stopped(url: String) = Unit

    override fun allowed(url: String) = Unit
}

private const val OVERLAY = """{"enabled":true,"sites":[],"rules":"||marker.test^","trusted":false}"""

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class FilterPortTest {
    private val file = ByteArray(RULES_CHUNK * 2 + 7) { (it * 31).toByte() }
    private val base = sha256(file)
    private val rules = PortRules(base, "file", OVERLAY)

    private fun exercise(
        content: ByteArray = file,
        source: (String) -> InputStream = { ByteArrayInputStream(content) },
        clock: () -> Long = { 0L },
        test: suspend CoroutineScope.(FilterPort, FakeExtension) -> Unit,
    ) = runBlocking {
        val port = FilterPort(this, Dispatchers.Unconfined, source, clock)
        test(port, FakeExtension(port))
    }

    @Test
    fun aSessionWaitsForItsPolicyAndItsBinding() = exercise { port, extension ->
        assertEquals(GeckoProtection.Checking, port.gate("one"))
        port.rules("space", rules)
        port.bind("one", "space", NoSink)
        assertTrue(extension.received.isEmpty())
        extension.start()
        assertEquals(listOf("rules", "tab"), extension.types())
        assertEquals("||marker.test^", extension.last("rules").getJSONObject("overlay").getString("rules"))
        assertEquals(GeckoProtection.Checking, port.gate("one"))
        extension.ready("space")
        assertEquals(GeckoProtection.Checking, port.gate("one"))
        extension.bound("one", "elsewhere")
        assertEquals(GeckoProtection.Checking, port.gate("one"))
        extension.bound("one", "space")
        assertEquals(GeckoProtection.Ready, port.gate("one"))
        // A session that nobody announced never counts as protected.
        assertEquals(GeckoProtection.Checking, port.gate("two"))
    }

    @Test
    fun anAnswerAboutOlderRulesIsNotEnough() = exercise { port, extension ->
        extension.start()
        port.rules("space", rules)
        val first = extension.last("rules").getLong("generation")
        port.rules("space", PortRules(base, "file", OVERLAY.replace("true", "false")))
        assertTrue(extension.last("rules").getLong("generation") > first)
        extension.say("ready", "context" to "space", "generation" to first)
        assertFalse(port.applied("space"))
        extension.ready("space")
        assertTrue(port.applied("space"))
        // The same rules again change nothing.
        val sent = extension.received.size
        port.rules("space", PortRules(base, "file", OVERLAY.replace("true", "false")))
        assertEquals(sent, extension.received.size)
    }

    @Test
    fun aRestartedExtensionGetsEverythingAgainBeforeAnythingLoads() = exercise { port, extension ->
        extension.start()
        port.rules("space", rules)
        port.bind("one", "space", NoSink)
        extension.ready("space")
        extension.bound("one", "space")
        assertEquals(GeckoProtection.Ready, port.gate("one"))
        port.disconnect(extension)
        assertEquals(GeckoProtection.Checking, port.gate("one"))
        val next = FakeExtension(port)
        next.start()
        assertEquals(listOf("rules", "tab"), next.types())
        assertEquals(GeckoProtection.Checking, port.gate("one"))
        // The process that went away can no longer confirm anything.
        extension.ready("space")
        extension.bound("one", "space")
        assertEquals(GeckoProtection.Checking, port.gate("one"))
        next.ready("space")
        next.bound("one", "space")
        assertEquals(GeckoProtection.Ready, port.gate("one"))
    }

    @Test
    fun aSilentConnectionIsReplacedAndNothingLoadsMeanwhile() {
        var now = 0L
        exercise(clock = { now }) { port, extension ->
            extension.start()
            port.rules("space", rules)
            port.bind("old", "space", NoSink)
            now = 60_000 // A healthy connection can be idle for a long time.
            port.bind("one", "space", NoSink)
            val waiting = async(Dispatchers.Unconfined) {
                port.awaitReady("one", "space", false) { fail() }
            }
            assertFalse(extension.closed)
            now += 5_000
            extension.ready("space")
            now += 7_999
            port.unbind("old")
            assertFalse(extension.closed)
            now++
            port.bind("two", "space", NoSink)
            assertTrue(extension.closed)
            assertFalse(port.connected)
            assertEquals(GeckoProtection.Checking, port.gate("one"))

            val next = FakeExtension(port)
            port.connect(next)
            port.unbind("two")
            assertTrue(next.received.isEmpty())
            next.say("hello", "version" to 1)
            assertEquals(listOf("rules", "tab"), next.types())
            assertEquals("one", next.last("tab").getString("session"))
            port.disconnect(extension)
            extension.ready("space")
            extension.bound("one", "space")
            next.bound("one", "space")
            assertFalse(waiting.isCompleted)
            next.ready("space")
            assertTrue(waiting.await())
        }
    }

    @Test
    fun aDisconnectedProcessIsWokenBeforeGivingUp() {
        var now = 0L
        exercise(clock = { now }) { port, extension ->
            port.rules("space", rules)
            port.bind("one", "space", NoSink)
            val attempts = mutableListOf<PortRecovery>()
            now = 60_000
            val waiting = async(Dispatchers.Unconfined) {
                port.awaitReady("one", "space", false) { attempts += it }
            }
            assertTrue(attempts.isEmpty())
            now += 3_000
            port.bind("two", "space", NoSink)
            assertEquals(listOf(PortRecovery.Wake), attempts)
            assertFalse(waiting.isCompleted)
            now += 5_000
            port.unbind("two")
            assertFalse(waiting.isCompleted)
            val expected = listOf(PortRecovery.Wake, PortRecovery.Reload)
            assertEquals(expected, attempts)
            now += 8_000
            port.bind("two", "space", NoSink)
            assertFalse(waiting.await())
            assertEquals(expected, attempts)
            assertEquals(GeckoProtection.Checking, port.gate("one"))

            val retry = async(Dispatchers.Unconfined) {
                port.awaitReady("one", "space", false) { fail() }
            }
            extension.start()
            extension.ready("space")
            extension.bound("one", "space")
            assertTrue(retry.await())
        }
    }

    @Test
    fun twoPagesShareOneReloadAndWaitForTheirOwnBindings() {
        var now = 0L
        exercise(clock = { now }) { port, extension ->
            port.rules("space", rules)
            var reloads = 0
            fun wait(session: String): Deferred<Boolean> {
                port.bind(session, "space", NoSink)
                return async(Dispatchers.Unconfined) {
                    port.awaitReady(session, "space", false) {
                        if (it == PortRecovery.Reload) reloads++
                    }
                }
            }
            val one = wait("one")
            val two = wait("two")
            now += 8_000
            port.bind("three", "space", NoSink)
            assertEquals(1, reloads)
            port.unbind("three")
            extension.start()
            assertEquals(listOf("rules", "tab", "tab"), extension.types())
            extension.bound("one", "space")
            assertFalse(one.isCompleted)
            extension.ready("space")
            assertTrue(one.await())
            assertFalse(two.isCompleted)
            extension.bound("two", "space")
            assertTrue(two.await())
            assertEquals(1, reloads)
        }
    }

    @Test
    fun aClosedPageCannotRestartTheConnection() = exercise { port, extension ->
        extension.start()
        port.rules("space", rules)
        port.bind("one", "space", NoSink)
        val waiting = async(Dispatchers.Unconfined) {
            port.awaitReady("one", "space", false) { fail() }
        }
        port.unbind("one")
        assertFalse(waiting.await())
        assertFalse(extension.closed)
    }

    @Test
    fun anExtensionThatSpeaksAnotherVersionGetsNoRules() = exercise { port, extension ->
        port.rules("space", rules)
        port.connect(extension)
        extension.say("hello", "version" to 2)
        port.bind("one", "space", NoSink)
        port.rules("other", rules)
        assertFalse(port.connected)
        assertTrue(extension.received.isEmpty())
    }

    @Test
    fun aPageInAnotherSpaceWaitsForThatSpacesRules() = exercise { port, extension ->
        extension.start()
        for (context in listOf("home", "work")) {
            port.rules(context, rules)
            extension.ready(context)
        }
        port.bind("one", "home", NoSink)
        port.bind("two", "home", NoSink)
        extension.bound("one", "home")
        extension.bound("two", "home")
        port.move("one", "work")
        assertEquals("work", extension.last("tab").getString("context"))
        assertEquals(GeckoProtection.Checking, port.gate("one"))
        assertEquals(GeckoProtection.Ready, port.gate("two"))
        extension.bound("one", "work")
        assertEquals(GeckoProtection.Ready, port.gate("one"))
        assertFalse("forget" in extension.types())
        port.unbind("two")
        assertEquals("home", extension.last("forget").getString("context"))
    }

    @Test
    fun closingTheLastPageOfASpaceForgetsItsRules() = exercise { port, extension ->
        extension.start()
        port.rules("private", rules)
        port.bind("one", "private", NoSink)
        port.unbind("one")
        assertEquals(listOf("rules", "tab", "closed", "forget"), extension.types())
        val next = FakeExtension(port)
        next.start()
        assertTrue(next.received.isEmpty())
        port.forget("private")
        assertTrue(next.received.isEmpty())
    }

    @Test
    fun theRulesFileArrivesWholeAndInOrder() = exercise { port, extension ->
        extension.start()
        port.rules("space", rules)
        extension.say("need", "base" to sha256(byteArrayOf(1)))
        yield()
        assertFalse("chunk" in extension.types())
        extension.say("need", "base" to base)
        coroutineContext.job.children.forEach { it.join() }
        val chunks = extension.received.filter { it.getString("type") == "chunk" }
        assertEquals(listOf(0, 1, 2), chunks.map { it.getInt("index") })
        assertEquals(listOf(false, false, true), chunks.map { it.getBoolean("last") })
        assertTrue(chunks.all { it.getString("data").length <= 256 * 1024 })
        val whole = chunks.map { Base64.getDecoder().decode(it.getString("data")) }
        assertArrayEquals(file, whole.reduce(ByteArray::plus))
        assertTrue(chunks.all { it.getString("base") == base })
    }

    @Test
    fun aFileOfWholeChunksStillHasALastOne() {
        val exact = ByteArray(RULES_CHUNK)
        exercise(exact) { port, extension ->
            extension.start()
            port.rules("space", PortRules(sha256(exact), "file", OVERLAY))
            extension.say("need", "base" to sha256(exact))
            coroutineContext.job.children.forEach { it.join() }
            val chunk = extension.received.single { it.getString("type") == "chunk" }
            assertTrue(chunk.getBoolean("last"))
        }
    }

    @Test
    fun aDamagedFileNeverGetsItsLastPiece() {
        exercise(file.copyOf().also { it[9] = 0 }) { port, extension ->
            extension.start()
            port.rules("space", rules)
            port.bind("one", "space", NoSink)
            extension.say("need", "base" to base)
            coroutineContext.job.children.forEach { it.join() }
            val chunks = extension.received.filter { it.getString("type") == "chunk" }
            assertTrue(chunks.none { it.getBoolean("last") })
            assertEquals(base, port.damaged("space"))
            assertEquals(GeckoProtection.Unavailable, port.gate("one"))
            // An earlier file takes its place.
            val earlier = PortRules(sha256(byteArrayOf(1)), "earlier", OVERLAY)
            port.rules("space", earlier)
            assertEquals(earlier.base, extension.last("rules").getString("base"))
            assertEquals(GeckoProtection.Checking, port.gate("one"))
            assertNull(port.damaged("space"))
        }
    }

    @Test
    fun aMissingFileFailsInsteadOfWaiting() {
        exercise(source = { File("/nowhere/rules").inputStream() }) { port, extension ->
            extension.start()
            port.rules("space", rules)
            extension.say("need", "base" to base)
            coroutineContext.job.children.forEach { it.join() }
            assertEquals(base, port.damaged("space"))
            assertFalse(port.applied("space"))
        }
    }

    @Test
    fun aBrokenTransferIsRepeatedOnceAndThenRefused() = exercise { port, extension ->
        extension.start()
        port.rules("space", rules)
        port.bind("one", "space", NoSink)
        extension.ready("space")
        extension.bound("one", "space")
        port.rules("space", PortRules(base, "file", OVERLAY.replace("true", "false")))
        val renewal = async(Dispatchers.Unconfined) {
            port.awaitReady("one", "space", true) { fail() }
        }
        assertFalse(renewal.isCompleted)
        fun reject(generation: Long) =
            extension.say("error", "context" to "space", "generation" to generation)
        val first = extension.last("rules").getLong("generation")
        reject(first)
        val retry = extension.last("rules").getLong("generation")
        assertTrue(retry > first)
        reject(first)
        extension.say("ready", "context" to "space", "generation" to first)
        assertFalse(renewal.isCompleted)
        reject(retry)
        assertFalse(renewal.await())
        assertEquals(listOf("rules", "tab", "rules", "rules"), extension.types())
        assertEquals(GeckoProtection.Unavailable, port.gate("one"))
        assertNull(port.damaged("space"))
        assertFalse(extension.closed)
    }

    @Test
    fun eventsReachOnlyTheirOwnPage() = exercise { port, extension ->
        val one = mutableListOf<Any>()
        val two = mutableListOf<Any>()
        fun sink(log: MutableList<Any>) =
            object : FilterSink {
                override fun filtering(enabled: Boolean, blocked: Long, recent: List<FilterHit>) {
                    log.add(listOf(enabled, blocked, recent))
                }

                override fun stopped(url: String) {
                    log += url
                }

                override fun allowed(url: String) {
                    log += "allowed $url"
                }
            }
        extension.start()
        port.rules("home", rules)
        port.bind("one", "home", sink(one))
        port.bind("two", "home", sink(two))
        fun event(session: String, json: String) =
            extension.say(
                "event",
                "session" to session,
                "context" to "home",
                "tabId" to 10007,
                "event" to JSONObject(json),
            )
        event("one", """{"Filtering":{"enabled":true,"blocked":3,"recent":[{"host":"ad.test","kind":"Script","count":2}]}}""")
        assertEquals(listOf<Any>(listOf(true, 3L, listOf(FilterHit("ad.test", "Script", 2)))), one)
        assertTrue(two.isEmpty())
        assertFalse(port.openStopped("two"))
        event("two", """{"Stopped":{"url":"https://bad.test/"}}""")
        // Nothing opens before the extension agreed, and only what was stopped.
        extension.say("allowed", "session" to "two", "context" to "home", "tabId" to 10007)
        assertEquals(listOf<Any>("https://bad.test/"), two)
        assertTrue(port.openStopped("two"))
        val request = extension.last("openStopped")
        assertEquals(10007, request.getInt("tabId"))
        assertEquals("https://bad.test/", request.getString("url"))
        extension.say("allowed", "session" to "two", "context" to "home", "tabId" to 10007)
        assertEquals("allowed https://bad.test/", two.last())
        assertFalse(port.openStopped("two"))
        event("gone", """{"Stopped":{"url":"https://bad.test/"}}""")
        assertEquals(1, one.size)
    }

    @Test
    fun aPageWithoutRulesIsNeverBoundAndEndsWithItsExtension() = exercise { port, extension ->
        val log = mutableListOf<Any>()
        fun open(session: String) =
            port.openUnfiltered(session, "https://lake.test/", { log.add("ended $session") }) {
                log.add("$session $it")
            }
        open("early")
        assertEquals(listOf<Any>("early false"), log)
        extension.start()
        port.rules("space", rules)
        port.bind("one", "space", NoSink)
        // A page of a Space can't give up its rules.
        open("one")
        assertEquals("one false", log.last())
        assertFalse("openUnfiltered" in extension.types())
        open("two")
        assertEquals("two", extension.last("openUnfiltered").getString("session"))
        assertEquals(1, extension.types().count { it == "tab" })
        extension.say("allowed", "session" to "two", "unfiltered" to true)
        assertEquals("two true", log.last())
        extension.say("ended", "session" to "two", "unfiltered" to true)
        assertEquals("ended two", log.last())
        port.closeUnfiltered("two")
        assertEquals("two", extension.last("closed").getString("session"))
        open("three")
        extension.say("error", "session" to "three", "unfiltered" to true)
        assertEquals("three false", log.last())
        open("four")
        port.disconnect(extension)
        assertEquals("ended four", log.last())
    }

    @Test
    fun theOverlayNeverAppearsInText() {
        assertFalse(rules.toString().contains("marker"))
    }
}
