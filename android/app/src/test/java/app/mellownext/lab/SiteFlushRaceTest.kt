package app.mellownext.lab

import app.mellownext.core.*
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class SiteFlushRaceTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun onlyAttachedPersistentProfilesFlushOnStop() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val spaces = BrowserPartitions(BrowserState(core, profiles = true))
            try {
                val caller = Thread.currentThread()
                val ordinary = requireNotNull(spaces.root.sites)
                assertTrue(spaces.saveCookies().isEmpty())
                val first = AtomicInteger()
                val second = AtomicInteger()
                ordinary.bindCookies(ordinary.webView) {
                    check(Thread.currentThread() !== caller)
                    first.incrementAndGet()
                }
                spaces.open(null, "Office", true)
                val separate = requireNotNull(spaces.current.sites)
                assertNotEquals(ordinary.webView, separate.webView)
                separate.bindCookies(separate.webView) { second.incrementAndGet() }
                assertEquals(setOf(ordinary, separate), spaces.saveCookies().toSet())
                assertEquals(1, first.get())
                assertEquals(1, second.get())
                // A failed provider is reported to the check without stopping other saves.
                separate.bindCookies(separate.webView) { error("provider gone") }
                assertEquals(listOf(ordinary), spaces.saveCookies())
                assertEquals(2, first.get())
            } finally {
                spaces.close()
            }
        }
        Unit
    }

    @Test
    fun comparisonAndUnavailableWebViewsHaveNoCookieWriter() {
        for (sites in
            listOf(
                MobileSites(UUID.randomUUID().toString(), testing = true),
                MobileSites(UUID.randomUUID().toString(), webViewPossible = false),
            )) {
            sites.acquire()
            try {
                sites.bindCookies(sites.webView) { error("unexpected cookie write") }
                assertNull(sites.saveCookies())
            } finally {
                sites.release()
            }
        }
    }

    @Test
    fun lockingStartsTheSaveBeforeRemovingAProtectedProfile() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            core.createProtected(core.beginProtected(), "the meadows above a still lake").use {
                child ->
                val state = newProtectedState(child, profiles = true, remember = true)
                val sites = requireNotNull(state.sites)
                val saved = CompletableDeferred<Unit>()
                assertSame(sites, state.sitePartition?.store)
                sites.bindCookies(sites.webView) { saved.complete(Unit) }
                state.close()
                withTimeout(5_000) { saved.await() }
                assertNull(sites.saveCookies())
                child.lock()
            }
        }
        Unit
    }

    @Test
    fun aSecondStopSavesChangesMadeDuringTheFirstFlush() = runBlocking {
        val sites = MobileSites(UUID.randomUUID().toString())
        val release = CountDownLatch(1)
        val count = AtomicInteger()
        val writing = CompletableDeferred<Unit>()
        sites.acquire()
        try {
            sites.bindCookies(sites.webView) {
                if (count.incrementAndGet() == 1) {
                    writing.complete(Unit)
                    check(release.await(10, TimeUnit.SECONDS))
                }
            }
            val first = requireNotNull(sites.saveCookies())
            withTimeout(5_000) { writing.await() }
            val second = requireNotNull(sites.saveCookies())
            assertNotSame(first, second)
            sites.release()
            release.countDown()
            assertTrue(withTimeout(5_000) { second.await() })
            assertTrue(first.isCompleted)
            assertEquals(2, count.get())
            assertTrue(MobileSites.readyToErase(sites.key))
        } finally {
            release.countDown()
            sites.release()
        }
        Unit
    }

    @Test
    fun erasureWaitsForALockSaveEvenAfterTheSpaceReopens() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val spaces = BrowserPartitions(BrowserState(core, profiles = true))
            val release = CountDownLatch(1)
            try {
                spaces.open(null, "Office", true)
                val first = spaces.current
                val id = requireNotNull(first.sitePartition).id
                val prior = requireNotNull(first.sites)
                val started = CompletableDeferred<Unit>()
                val finished = CompletableDeferred<Unit>()
                prior.bindCookies(prior.webView) {
                    started.complete(Unit)
                    check(release.await(10, TimeUnit.SECONDS))
                    finished.complete(Unit)
                }
                spaces.lock(first)
                withTimeout(5_000) { started.await() }
                assertNull(prior.saveCookies())
                spaces.open(id, "", true)
                val next = spaces.current
                assertNotSame(prior, next.sites)
                assertEquals(prior.key, next.sites?.key)
                next.clearSites()
                next.drain()
                assertNotEquals(prior.key, next.sites?.key)
                // No live windows remain on this key. The only remaining owner is the write.
                val ready =
                    async(start = CoroutineStart.UNDISPATCHED) {
                        MobileSites.readyToErase(prior.key)
                    }
                assertFalse(ready.isCompleted)
                release.countDown()
                assertTrue(withTimeout(5_000) { ready.await() })
                var erased: String? = null
                next.removeRetiredSites { old, _ ->
                    assertTrue(finished.isCompleted)
                    erased = old.key
                    true
                }
                assertEquals(prior.key, erased)
            } finally {
                release.countDown()
                spaces.close()
            }
        }
        Unit
    }

    @Test
    fun aSecondWindowMustNotEraseAProfileTheFirstWindowStillShows() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val first = BrowserState(core, profiles = true)
            // BrowserProfiles.open returns the same Session to a new Activity.
            val second = BrowserState(core, profiles = true)
            try {
                val id = core.openUrl("", "https://lake.test").id
                core.perform(Action.TAB_ENGINE, id, "Chromium")
                first.observe()
                first.select(id)
                val page = requireNotNull(first.current)
                assertEquals(Engine.Chromium, page.engine)
                val live = requireNotNull(page.sites).webView
                second.clearSites()
                second.drain()
                var erasedLive = false
                second.removeRetiredSites { sites, _ ->
                    erasedLive = erasedLive || (page.alive && sites.webView == live)
                    false
                }
                assertFalse("Erased a profile that still has a live page", erasedLive)
                first.close()
                val removed = mutableListOf<String>()
                second.removeRetiredSites { old, _ ->
                    removed += old.webView
                    true
                }
                assertEquals(listOf(live), removed)
            } finally {
                second.close()
                first.close()
            }
        }
        Unit
    }
}
