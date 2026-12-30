package app.mellownext.lab

import android.view.KeyEvent
import app.mellownext.core.Session
import app.mellownext.core.SpaceKind
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(application = StorageTestApplication::class, sdk = [35])
class MobileShortcutsTest {
    @get:Rule val folder = TemporaryFolder()

    private fun key(
        code: Int,
        modifiers: Int = KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON,
        repeat: Int = 0,
        action: Int = KeyEvent.ACTION_DOWN,
    ) = KeyEvent(1L, 3L, action, code, repeat, modifiers)

    @Test
    fun ordinaryAndOpenChildSpacesCycleWithCtrlShiftPageKeysAndRespectLock() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val root = BrowserState(core, profiles = false)
            val spaces = BrowserPartitions(root)
            try {
                val home = root.side.spaceId
                val work = core.createSpace("Work")
                root.observe()
                spaces.open(null, "Field", chromium = false)
                val child = spaces.current
                val field = requireNotNull(child.sitePartition).id
                assertEquals(listOf(home, work, field), spaces.spaces().map { it.id })
                assertEquals(SpaceKind.ISOLATED, spaces.spaces().last().kind)

                // Preserve unshifted Ctrl+PageUp/PageDown for tab stepping.
                assertFalse(child.shortcut(key(KeyEvent.KEYCODE_PAGE_DOWN, KeyEvent.META_CTRL_ON)))
                assertFalse(child.shortcut(key(KeyEvent.KEYCODE_PAGE_UP, KeyEvent.META_CTRL_ON)))
                assertSame(child, spaces.current)

                // Cycle forward across ordinary Spaces and the open isolated child, wrapping
                // around.
                assertTrue(child.shortcut(key(KeyEvent.KEYCODE_PAGE_DOWN)))
                assertSame(root, spaces.current)
                assertEquals(home, root.activeSpaceId())

                assertTrue(root.shortcut(key(KeyEvent.KEYCODE_PAGE_DOWN)))
                assertSame(root, spaces.current)
                assertEquals(work, root.activeSpaceId())

                assertTrue(root.shortcut(key(KeyEvent.KEYCODE_PAGE_DOWN)))
                assertSame(child, spaces.current)
                assertEquals(field, child.activeSpaceId())

                // Inactive state refuses without swallowing the shortcut.
                assertFalse(root.shortcut(key(KeyEvent.KEYCODE_PAGE_DOWN)))
                assertSame(child, spaces.current)

                // Cycle backward through the same strip order.
                assertTrue(child.shortcut(key(KeyEvent.KEYCODE_PAGE_UP)))
                assertSame(root, spaces.current)
                assertEquals(work, root.activeSpaceId())

                assertTrue(root.shortcut(key(KeyEvent.KEYCODE_PAGE_UP)))
                assertSame(root, spaces.current)
                assertEquals(home, root.activeSpaceId())

                assertTrue(root.shortcut(key(KeyEvent.KEYCODE_PAGE_UP)))
                assertSame(child, spaces.current)
                assertEquals(field, child.activeSpaceId())

                // Locking the isolated child removes it from the visible strip.
                spaces.lock(child)
                assertSame(root, spaces.current)
                assertEquals(home, root.activeSpaceId())
                assertEquals(listOf(home, work), spaces.spaces().map { it.id })

                assertTrue(root.shortcut(key(KeyEvent.KEYCODE_PAGE_DOWN)))
                assertEquals(work, root.activeSpaceId())
                assertTrue(root.shortcut(key(KeyEvent.KEYCODE_PAGE_DOWN)))
                assertEquals(home, root.activeSpaceId())

                // Locking the session refuses cycling without swallowing the key event.
                core.lock()
                root.observe()
                assertTrue(root.side.locked)
                assertFalse(root.shortcut(key(KeyEvent.KEYCODE_PAGE_DOWN)))
                assertFalse(root.shortcut(key(KeyEvent.KEYCODE_PAGE_UP)))
                assertEquals(home, root.activeSpaceId())

                core.unlock()
                root.observe()
                assertTrue(root.shortcut(key(KeyEvent.KEYCODE_PAGE_DOWN)))
                assertEquals(work, root.activeSpaceId())
            } finally {
                spaces.close()
            }
        }
        Unit
    }

    @Test
    fun spaceCycleShortcutDoesNotSwallowOverSheetOrLinkChoice() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val root = BrowserState(core, profiles = false)
            val spaces = BrowserPartitions(root)
            try {
                val home = root.side.spaceId
                val work = core.createSpace("Work")
                root.observe()

                root.show(Card.Settings)
                assertEquals(Card.Settings, root.sheet?.card)
                assertFalse(root.shortcut(key(KeyEvent.KEYCODE_PAGE_DOWN)))
                assertFalse(root.shortcut(key(KeyEvent.KEYCODE_PAGE_UP)))
                assertEquals(home, root.activeSpaceId())
                root.dismiss()

                root.choosingLink = true
                assertFalse(root.shortcut(key(KeyEvent.KEYCODE_PAGE_DOWN)))
                assertEquals(home, root.activeSpaceId())
                root.choosingLink = false

                assertFalse(root.shortcut(key(KeyEvent.KEYCODE_PAGE_DOWN, repeat = 1)))
                assertFalse(
                    root.shortcut(key(KeyEvent.KEYCODE_PAGE_DOWN, action = KeyEvent.ACTION_UP))
                )
                assertEquals(home, root.activeSpaceId())

                assertTrue(root.shortcut(key(KeyEvent.KEYCODE_PAGE_DOWN)))
                assertEquals(work, root.activeSpaceId())
            } finally {
                spaces.close()
            }
        }
        Unit
    }

    @Test
    fun manualLockShortcutKeepsDraftUntilConfirmedAndLocksCleanSpace() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val root = BrowserState(core, profiles = false)
            val spaces = BrowserPartitions(root)
            try {
                spaces.open(null, "Field", chromium = false)
                val child = spaces.current
                child.open("https://example.test/form")
                child.drain()
                val draft = requireNotNull(child.current)
                draft.userInput()
                assertTrue(child.hasLocalEdits)

                assertTrue(child.lockShortcut(key(KeyEvent.KEYCODE_L)) { spaces.lock(child) })
                assertSame(child, spaces.current)
                assertSame(draft, child.current)
                assertTrue(draft.alive && draft.edited)
                assertEquals(Card.Hide, child.sheet?.card)
                child.dismiss()
                assertSame(child, spaces.current)
                assertTrue(draft.alive)

                // Confirmation uses the immediate lock action.
                spaces.lock(child)
                assertSame(root, spaces.current)
                assertFalse(draft.alive)

                spaces.open(null, "Clean", chromium = false)
                val clean = spaces.current
                assertFalse(clean.hasLocalEdits)
                assertTrue(clean.lockShortcut(key(KeyEvent.KEYCODE_L)) { spaces.lock(clean) })
                assertSame(root, spaces.current)
            } finally {
                spaces.close()
            }
        }
        Unit
    }

    @Test
    fun manualLockShortcutDoesNotDisplaceAnActiveOverlay() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val root = BrowserState(core, profiles = false)
            val spaces = BrowserPartitions(root)
            try {
                spaces.open(null, "Field", chromium = false)
                val child = spaces.current
                child.show(Card.Settings)
                assertTrue(child.lockShortcut(key(KeyEvent.KEYCODE_L)) { spaces.lock(child) })
                assertSame(child, spaces.current)
                assertEquals(Card.Settings, child.sheet?.card)
                child.dismiss()
                child.choosingLink = true
                assertTrue(child.lockShortcut(key(KeyEvent.KEYCODE_L)) { spaces.lock(child) })
                assertSame(child, spaces.current)
                child.choosingLink = false
                assertFalse(
                    child.lockShortcut(key(KeyEvent.KEYCODE_L, repeat = 1)) { spaces.lock(child) }
                )
                assertFalse(
                    child.lockShortcut(key(KeyEvent.KEYCODE_L, action = KeyEvent.ACTION_UP)) {
                        spaces.lock(child)
                    }
                )
                assertFalse(root.lockShortcut(key(KeyEvent.KEYCODE_L)) { spaces.lock(root) })
            } finally {
                spaces.close()
            }
        }
        Unit
    }
}
