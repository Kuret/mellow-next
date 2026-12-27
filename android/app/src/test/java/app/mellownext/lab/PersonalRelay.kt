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
