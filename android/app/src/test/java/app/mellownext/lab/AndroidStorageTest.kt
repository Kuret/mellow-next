package app.mellownext.lab

import app.mellownext.core.LabException
import app.mellownext.core.Session
import java.io.File
import javax.crypto.KeyGenerator
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

internal fun testStore(): AndroidStorage {
    val key = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
    return AndroidStorage { key }
}

// Robolectric has no Android Keystore service. Use the same GCM provider interface
// with an in-memory test key, exercised through the real UniFFI callbacks.
class StorageTestApplication : LabApplication() {
    internal val rules = TestFilters()

    override fun createFilters() =
        Filters(
            kotlinx.coroutines.MainScope(),
            { FilterFolders(noBackupFilesDir, noBackupFilesDir) },
            { _, _ -> rules },
            kotlinx.coroutines.Dispatchers.Unconfined,
        )

    internal override fun deviceStorage() = testStore()
}

class AndroidStorageTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun randomNoncesAuthenticatedSlotsAndUnavailableKeys() {
        val store = testStore()
        val bytes = ByteArray(43) { it.toByte() }
        val copy = bytes.clone()
        val wrapped = checkNotNull(store.protect("one", copy))
        assertTrue(copy.all { it == 0.toByte() })
        val next = checkNotNull(store.protect("one", bytes.clone()))
        assertFalse(next.contentEquals(wrapped))
        assertArrayEquals(bytes, store.recover("one", wrapped))
        assertNull(store.recover("two", wrapped))
        assertNull(testStore().recover("one", wrapped))
        assertNull(store.recover("one", wrapped.copyOf(14)))
        wrapped[10] = (wrapped[10].toInt() xor 1).toByte()
        assertNull(store.recover("one", wrapped))
        val denied = AndroidStorage { throw SecurityException() }
        assertNull(denied.protect("one", bytes))
        assertTrue(bytes.all { it == 0.toByte() })
        assertNull(denied.recover("one", next))
    }

    @Test
    fun nativeProfileReopensOnlyWithTheSameStore() {
        val root = folder.newFolder()
        val directory = root.path
        val store = testStore()
        val first = Session.openBrowser(directory, store)
        val tab = first.openUrl("", "https://device.test/")
        first.lock()
        first.unlock()
        first.close()
        val record = File(root, "local.mellow.json")
        val stored = record.readText()
        assertTrue(stored.contains("mellowDevice"))
        assertFalse(stored.contains("endpoint") || stored.contains("token"))
        assertThrows(LabException.Profile::class.java) {
            Session.openBrowser(directory, testStore())
        }
        assertEquals(stored, record.readText())
        val reopened = Session.openBrowser(directory, store)
        try {
            assertEquals(tab.id, reopened.sidebar().rows.single().id)
        } finally {
            reopened.close()
        }
    }
}
