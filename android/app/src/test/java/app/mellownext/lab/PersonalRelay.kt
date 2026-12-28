package app.mellownext.lab

import java.io.File
import java.util.concurrent.TimeUnit

/** A loopback-only process. Never put the setup code on a command line or in a log. */
internal fun <T> withPersonalRelay(dir: File, block: (String) -> T): T {
    val executable = checkNotNull(System.getProperty("mellow.relay"))
    val database = File(dir, "relay.sqlite")
    fun command(vararg args: String) =
        ProcessBuilder(executable, *args).redirectError(ProcessBuilder.Redirect.INHERIT).start()
    fun code(action: String, address: String, name: String): String {
        val file = File(dir, name)
        val issue = command(action, database.path, "ws://$address/v1/live", file.path)
        try {
            check(issue.waitFor(12, TimeUnit.SECONDS) && issue.exitValue() == 0)
            return file.readText().trim()
        } finally {
            issue.destroyForcibly()
            file.delete()
        }
    }
    code("init", "127.0.0.1:1", "initial")
    val relay = command("serve", database.path, "127.0.0.1:0")
    try {
        val address = relay.inputStream.bufferedReader().readLine().substringAfterLast(" ")
        check(address.startsWith("127.0.0.1:"))
        return block(code("reissue", address, "setup"))
    } finally {
        relay.destroy()
        if (!relay.waitFor(3, TimeUnit.SECONDS)) relay.destroyForcibly().waitFor()
    }
}

/** A real short-lived direct relay for the desktop JVM tests. */
internal fun withDirectRelay(dir: File, block: (String, () -> String) -> Unit) {
    val executable = checkNotNull(System.getProperty("mellow.relay"))
    val data = File(dir, "direct-relay")
    val endpoint =
        java.net.ServerSocket(0, 1, java.net.InetAddress.getByName("127.0.0.1")).use {
            "127.0.0.1:${it.localPort}"
        }
    fun command(name: String, vararg args: String) =
        ProcessBuilder(executable, name, data.path, *args).redirectError(File("/dev/null")).start()
    fun run(name: String, vararg args: String): String {
        val process = command(name, *args)
        return try {
            check(process.waitFor(18, TimeUnit.SECONDS) && process.exitValue() == 0)
            process.inputStream.bufferedReader().use { it.readText().trim() }
        } finally {
            process.destroyForcibly()
        }
    }
    run("init-direct", endpoint)
    val relay = command("serve-direct", endpoint)
    try {
        val reader = relay.inputStream.bufferedReader()
        repeat(2) { check(reader.readLine() != null) }
        check(reader.readLine().endsWith(endpoint))
        val setup = File(data, "setup-code.txt")
        val code = setup.readText().trim()
        setup.delete()
        block(code) {
            run("renew-direct")
            run("server-code")
        }
    } finally {
        relay.destroy()
        if (!relay.waitFor(3, TimeUnit.SECONDS)) relay.destroyForcibly().waitFor()
    }
}
