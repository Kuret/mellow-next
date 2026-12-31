package app.mellownext.lab

import app.mellownext.core.Action
import app.mellownext.core.Session
import app.mellownext.core.Sidebar
import app.mellownext.core.Visit
import java.util.concurrent.TimeUnit
import kotlin.system.exitProcess

// One real Kotlin/JNA session, driven over pipes by the private desktop
// handoff test. Keep the identity and address returned by the opening edit.
object LabPeer {
    private fun Session.await(matches: (Sidebar) -> Boolean) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(20)
        do {
            val side = sidebar()
            if (side.connected && side.pending == 0uL && matches(side)) {
                check(!side.locked && side.conflicts == 0uL)
                return
            }
            Thread.sleep(20)
        } while (System.nanoTime() < deadline)
        error("timeout")
    }

    private fun Session.serve() {
        val visits = mutableMapOf<String, Visit>()
        await { true }
        println("READY")
        while (true) {
            val fields = readln().split(' ')
            when (fields[0]) {
                "open" -> {
                    val tab = openUrl("", fields[1])
                    beginRename(false, tab.id).use { it.save(fields[2]) }
                    visits[fields[2]] = tab
                    await { true }
                }
                "observe" -> {
                    await { home ->
                        val row = home.rows.singleOrNull { it.url == fields[1] }
                        val visit = row?.let { currentVisit(it.id) } ?: return@await false
                        if (visit.url != fields[1] || row.title != fields[2]) return@await false
                        visits[fields[2]] = visit
                        true
                    }
                }
                "space" -> {
                    createSpace(fields[1])
                    await { true }
                }
                "check" -> {
                    val original = visits.getValue(fields[2])
                    await { home ->
                        val space =
                            if (fields[1] == "home") home
                            else {
                                val id =
                                    home.spaces.singleOrNull { it.name == fields[1] }?.id
                                        ?: return@await false
                                workspace(id).takeIf { it.spaceId == id } ?: return@await false
                            }
                        val row = space.rows.singleOrNull { it.id == original.id }
                        val copies =
                            home.spaces.sumOf { info ->
                                val current = workspace(info.id)
                                if (current.spaceId != info.id || current.sequence != home.sequence)
                                    return@await false
                                current.rows.count {
                                    it.id == original.id || it.url == original.url
                                }
                            }
                        copies == 1 &&
                            home.essentials.none {
                                it.id == original.id || it.url == original.url
                            } &&
                            row != null &&
                            !row.recovered &&
                            row.url == original.url &&
                            row.title == fields[3]
                    }
                }
                "engine",
                "check-engine" -> {
                    val tab = visits.getValue(fields[1])
                    if (fields[0] == "engine") perform(Action.TAB_ENGINE, tab.id, fields[2])
                    await { home ->
                        home.rows
                            .singleOrNull { it.id == tab.id }
                            ?.let {
                                it.tabEngine == fields[2] && it.requested == fields[2]
                            } == true
                    }
                }
                "gone" -> {
                    val tab = visits.getValue(fields[1])
                    await { home ->
                        currentVisit(tab.id) == null &&
                            home.spaces.all { info ->
                                val side = workspace(info.id)
                                (side.rows + side.essentials).none {
                                    it.id == tab.id || it.url == tab.url
                                }
                            }
                    }
                }
                "done" -> return
                else -> error("command")
            }
            println("OK")
        }
    }

    @JvmStatic
    fun main(args: Array<String>) {
        // Never echo a profile or an address on failure.
        try {
            Session.open(args[0], args[1]).use { it.serve() }
            println("OK")
        } catch (_: Exception) {
            println("FAIL")
            exitProcess(1)
        }
    }
}
