package app.mellownext.lab

import com.sun.net.httpserver.HttpServer
import java.net.InetSocketAddress
import java.util.concurrent.ConcurrentLinkedQueue
import org.junit.After
import org.junit.Assert.*
import org.junit.Test

class ProbeResourcesTest {
    private val seen = ConcurrentLinkedQueue<String>()
    private val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
    private val base = "http://127.0.0.1:${server.address.port}"
    private val client = ProbeResources("$base/case/test/ordinary")

    init {
        server.createContext("/") { exchange ->
            val path = exchange.requestURI.path
            seen.add(path)
            val redirect =
                when (path) {
                    "/via" -> "/ads/redirected.js"
                    "/worker-via" -> "/ads/worker-redirected"
                    "/offsite" -> "http://127.0.0.1:1/unrelated"
                    "/loop" -> "/loop"
                    "/allowed" -> "/control.js"
                    else -> null
                }
            if (redirect != null) {
                exchange.responseHeaders.add("Location", redirect)
                exchange.sendResponseHeaders(307, -1)
            } else {
                val body = if (path == "/large") ByteArray(66000) else "control".toByteArray()
                exchange.responseHeaders.add("Content-Type", "application/javascript")
                exchange.sendResponseHeaders(200, body.size.toLong())
                exchange.responseBody.use { it.write(body) }
            }
            exchange.close()
        }
        server.start()
    }

    @After
    fun close() {
        server.stop(0)
    }

    @Test
    fun ordinaryAndWorkerRedirectsStopBeforeAnAdTarget() {
        for (path in listOf("/ads/direct.js", "/via", "/worker-via", "/offsite")) {
            assertEquals(403, client.get(base + path).status)
        }
        assertEquals(listOf("/via", "/worker-via", "/offsite"), seen.toList())
    }

    @Test
    fun permittedControlsAndScriptTypeSurvive() {
        val response = client.get("$base/allowed")
        assertEquals(200, response.status)
        assertEquals("application/javascript", response.type)
        assertArrayEquals("control".toByteArray(), response.content)
        assertEquals(listOf("/allowed", "/control.js"), seen.toList())
    }

    @Test
    fun rejectsUnexpectedOriginsAndBoundsTraffic() {
        assertThrows(IllegalArgumentException::class.java) {
            ProbeResources("https://example.test/")
        }
        for (url in
            listOf("http://127.0.0.1:1/x", "file:///tmp/x", "$base/%61ds/x", "$base/a/../ads/x")) {
            assertEquals(403, client.get(url).status)
        }
        assertTrue(seen.isEmpty())
        assertEquals(403, client.get("$base/loop").status)
        assertEquals(5, seen.size)
        assertEquals(502, client.get("$base/large").status)
    }
}
