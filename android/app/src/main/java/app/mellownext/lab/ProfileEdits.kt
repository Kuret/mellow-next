package app.mellownext.lab

import app.mellownext.core.*
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.*
import kotlinx.coroutines.selects.select

private fun TabPick.snapshot() = copy(gridIds = gridIds.toList())

/** Command data for the window's writer. No renderer or completion callback. */
internal sealed class WindowEdit(val space: String? = null, val handoff: Boolean = true) {
    abstract fun write(core: Session): String

    // The destination belongs to the New tab sheet, even if the sidebar has moved on.
    class NewTab(private val destination: String, private val url: String) : WindowEdit() {
        override fun write(core: Session) = core.openUrl(destination, url).id
    }

    class Navigate(
        private val id: String,
        private val revision: String,
        private val url: String,
    ) : WindowEdit() {
        override fun write(core: Session) = core.navigate(id, revision, url).id
    }

    data object Hide : WindowEdit() {
        override fun write(core: Session): String {
            core.lock()
            return ""
        }
    }

    class Close(private val id: String, private val folder: Boolean) : WindowEdit() {
        override fun write(core: Session): String {
            if (folder) core.perform(Action.CLOSE, id, "") else core.closeTab(id)
            return id
        }
    }

    class CloseSelection(review: CloseReview) : WindowEdit(review.space) {
        private val confirmed =
            review.copy(
                picks = review.picks.map { it.snapshot() },
                navigations = review.navigations.toList(),
                title = "",
                detail = "",
            )

        override fun write(core: Session): String {
            core.closeSelected(confirmed)
            return ""
        }
    }

    // History names an exact entry. Reopen latest resolves against the stack
    // at execution and belongs to the foreground window's writer.
    class Restore(private val source: String, private val token: String?) :
        WindowEdit(source, handoff = token != null) {
        override fun write(core: Session): String =
            (if (token == null) core.reopen(source) else core.restoreTab(source, token)).id
    }

    class ResizeDivider(
        space: String,
        private val grid: String,
        private val revision: String,
        private val divider: String,
        private val percent: UByte,
        private val stacked: Boolean,
    ) : WindowEdit(space) {
        override fun write(core: Session): String {
            core.setDivider(grid, revision, divider, percent, stacked)
            return ""
        }
    }

    class SwapPane(
        space: String,
        private val tab: String,
        private val grid: String,
        private val revision: String,
    ) : WindowEdit(space) {
        override fun write(core: Session): String {
            core.swapPane(grid, revision, tab)
            return tab
        }
    }

    class DetachPane(
        space: String,
        private val tab: String,
        private val grid: String,
        private val revision: String,
    ) : WindowEdit(space) {
        override fun write(core: Session): String {
            core.detachPane(grid, revision, tab)
            return tab
        }
    }

    class RemoveSplit(
        space: String,
        private val grid: String,
        private val revision: String,
    ) : WindowEdit(space) {
        override fun write(core: Session): String {
            core.removeSplit(grid, revision)
            return ""
        }
    }

    class Rename(
        private val ticket: RenameTicket,
        private val id: String,
        private val title: String,
    ) : WindowEdit() {
        constructor(
            core: Session,
            id: String,
            title: String,
            isSpace: Boolean = false,
        ) : this(core.beginRename(isSpace, id), id, title)

        override fun write(core: Session): String {
            ticket.use { it.save(title) }
            return id
        }
    }

    class Folder(
        private val source: String,
        private val parent: String,
        private val title: String,
        tabs: List<TabPick>,
    ) : WindowEdit(source) {
        private val picks = tabs.map { it.snapshot() }

        override fun write(core: Session) = core.folderWithTabs(source, parent, title, picks)
    }

    class SplitSelected(
        private val source: String,
        tabs: List<TabPick>,
        private val stacked: Boolean,
    ) : WindowEdit(source) {
        private val picks = tabs.map { it.snapshot() }

        override fun write(core: Session): String = core.splitSelected(source, picks, stacked)
    }

    class SplitAt(
        private val source: String,
        tabs: List<TabPick>,
        target: TabPick,
        private val revision: String?,
        private val edge: SplitEdge,
    ) : WindowEdit(source) {
        private val picks = tabs.map { it.snapshot() }
        private val pane = target.snapshot()

        override fun write(core: Session): String {
            core.splitAt(
                source,
                picks,
                pane,
                revision,
                edge,
            )
            return pane.id
        }
    }

    class PlaceRow(
        private val source: String,
        item: TabPick,
        private val placement: DropTarget,
        private val anchor: String,
    ) : WindowEdit(source) {
        private val pick = item.snapshot()

        override fun write(core: Session): String {
            core.placeSeenRow(pick, source, placement, anchor)
            return pick.id
        }
    }

    class MoveRelative(
        private val source: String,
        private val action: Action,
        private val item: String,
        private val position: String,
    ) : WindowEdit(source) {
        override fun write(core: Session): String {
            core.moveRelative(action, item, position, source)
            return item
        }
    }

    class PlaceTabs(
        private val source: String,
        tabs: List<TabPick>,
        private val placement: DropTarget,
        private val anchor: String,
    ) : WindowEdit(source) {
        private val picks = tabs.map { it.snapshot() }

        override fun write(core: Session): String {
            core.placeTabs(source, picks, placement, anchor)
            return picks.first().id
        }
    }

    class NewSpace(private val title: String) : WindowEdit() {
        override fun write(core: Session) = core.createSpace(title)
    }
}

/**
 * Submitted and released on the main thread. The profile only owns command data. A ticket waits for
 * both the preceding edit and its turn in its own window's writer. On final destruction the latter
 * comes from the writer's stop signal.
 */
internal class ProfileEdits(private val profiles: BrowserProfiles) {
    class Ticket(
        val edit: WindowEdit,
        val access: Deferred<Unit>,
        private val ready: CompletableDeferred<Boolean>,
        val result: Deferred<String?>,
    ) {
        val released
            get() = ready.isCompleted

        fun release(allowed: Boolean) {
            ready.complete(allowed)
        }
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var last: Job? = null
    private var finishing: Job? = null
    private val access = AtomicReference(CompletableDeferred<Unit>())

    fun attached(core: Session) = core === profiles.currentSession()

    fun locked(core: Session) {
        revoke(core, access.get())
    }

    private fun revoke(core: Session, grant: CompletableDeferred<Unit>) {
        if (attached(core) && access.compareAndSet(grant, CompletableDeferred<Unit>()))
            grant.complete(Unit)
    }

    fun current(core: Session, ticket: Ticket) = ticket.access === access.get() && attached(core)

    fun accept(core: Session, edit: WindowEdit): Ticket {
        val grant = access.get()
        val ready = CompletableDeferred<Boolean>()
        val previous = last
        val result = scope.async {
            previous?.join()
            // A stopped window can still own an unreleased ticket when its
            // profile is replaced. Do not hold up the replacement's writer.
            val allowed = select {
                grant.onJoin { false }
                ready.onAwait { it }
            }
            if (!allowed || grant !== access.get() || !attached(core)) return@async null
            try {
                edit.write(core).also { if (edit === WindowEdit.Hide) revoke(core, grant) }
            } catch (e: LabException.Locked) {
                // A rename editor may predate a lock that has already been lifted.
                if (attached(core) && core.sidebar().locked) revoke(core, grant)
                throw e
            }
        }
        last = result
        return Ticket(edit, grant, ready, result)
    }

    fun finish(stopped: Deferred<Unit>, edits: List<Ticket>) {
        val previous = finishing
        finishing = scope.launch {
            stopped.await()
            for (ticket in edits) ticket.release(true)
            previous?.join()
            for (ticket in edits) ticket.result.join()
        }
    }

    suspend fun awaitFinished() {
        while (true) {
            val current = finishing ?: return
            current.join()
            if (finishing === current) return
        }
    }
}
