package app.mellownext.lab

import android.util.SparseArray
import android.view.View
import android.view.ViewGroup
import android.view.ViewStructure
import android.view.autofill.AutofillManager
import android.view.autofill.AutofillValue
import android.webkit.ServiceWorkerController
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import androidx.compose.ui.viewinterop.AndroidView
import app.mellownext.core.MobilePasswords
import app.mellownext.core.PasswordPolicy
import app.mellownext.core.PasswordReason
import app.mellownext.core.PasswordState
import app.mellownext.core.Session
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.mozilla.geckoview.GeckoView
import org.robolectric.Robolectric
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowAutofillManager
import org.robolectric.shadows.ShadowViewGroup
import org.robolectric.shadows.ShadowWebView

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35], shadows = [ShadowWorkers::class, FakeFormEngine::class, FormService::class])
class PageAutofillTest {
    @get:Rule val folder = TemporaryFolder()
    @get:Rule val compose = createEmptyComposeRule()

    private val address = "https://lake.example:8443/path"
    private val response =
        SparseArray<AutofillValue>().apply {
            put(1, AutofillValue.forText("test item"))
        }

    private fun create(
        core: Session,
        engine: Engine = Engine.Chromium,
        owner: (MobileTab) -> Boolean = { true },
    ): MobileTab {
        core.openUrl("", address)
        return MobileTab(
            core.sidebar().rows.single(),
            engine,
            { tab, action -> tab.document.action(core) },
            { _, _ -> fail() },
            MobileSites(core.mobileSiteId()),
            accessOwner = owner,
            filter = openFilter(),
        ).also { tab ->
            tab.forms.scope = { unconfigured }
        }
    }

    @Test
    fun onlyAllAndUnconfiguredOfferPerPageApproval() {
        for (state in PasswordState.entries) {
            for (reason in PasswordReason.entries) {
                val scope = AutofillScope("", 1uL, PasswordPolicy(state, reason))
                assertEquals(
                    state == PasswordState.ELIGIBLE &&
                        reason in listOf(PasswordReason.UNCONFIGURED, PasswordReason.ALL),
                    scope.eligible,
                )
            }
        }
        Session.open(folder.newFolder().path, null).use { plain ->
            MobilePasswords(plain).use { assertFalse(it.autofillScope("")!!.eligible) }
        }
    }

    @Test
    fun deviceChangesAndLockInvalidatePriorReviewsWithoutAnotherPageLoad() {
        val window = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            Session.openBrowser(folder.newFolder().path, testStore()).use { core ->
                MobilePasswords(core).use { settings ->
                    val tab = create(core)
                    val forms = tab.forms
                    val native = ChromiumSurface(window.get(), forms)
                    window.get().setContentView(native)
                    window.windowFocusChanged(true)
                    tab.access.attach(native) { it == address }
                    tab.lifecycle(true, true)
                    tab.started()
                    tab.committed(address, true)
                    tab.finished(true)
                    var space = core.sidebar().spaceId
                    forms.scope = { settings.autofillScope(space) }
                    val document = requireNotNull(tab.access.current)
                    val review = requireNotNull(forms.offer)
                    assertFalse(forms.approved)
                    assertTrue(forms.approve(review))
                    assertTrue(forms.provide(native))
                    settings.setOffersEnabled(false)
                    settings.setOffersEnabled(true)
                    assertFalse(forms.accept(native))
                    assertFalse(forms.approved)
                    checkPrivateForm(native)
                    assertFalse(forms.approve(review))
                    val next = requireNotNull(forms.offer)
                    assertTrue(forms.approve(next))
                    assertTrue(forms.provide(native))
                    space = core.createSpace("Other")
                    assertFalse(forms.accept(native))
                    assertFalse(forms.approve(next))
                    assertTrue(forms.approve(requireNotNull(forms.offer)))
                    settings.setOffersEnabled(false)
                    forms.update()
                    assertFalse(forms.approved)
                    assertNull(forms.offer)
                    assertSame(document, tab.access.current)
                    settings.setOffersEnabled(true)
                    assertTrue(forms.approve(requireNotNull(forms.offer)))
                    assertTrue(forms.provide(native))
                    core.lock()
                    assertFalse(forms.accept(native))
                    assertFalse(forms.approved)
                    assertNull(forms.offer)
                    assertFalse(tab.edited)
                    tab.destroy()
                    native.destroy()
                }
            }
        } finally {
            window.pause().stop().destroy()
        }
    }

    @Test
    fun onlyAReviewedDocumentReachesTheProviderThroughCompose() {
        val window = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            Session.open(folder.newFolder().path, null).use { core ->
                val tab = create(core)
                val engine = ChromiumPage(tab, Dispatchers.Unconfined) { _, _ -> ServiceWorkerController.getInstance() }
                tab.driver = engine
                val activity = window.get()
                val native = engine.attach(activity) as WebView
                val driver = Shadow.extract<FakeFormEngine>(native)
                val manager =
                    Shadow.extract<FormService>(
                        activity.getSystemService(AutofillManager::class.java)
                    )
                val forms = tab.forms
                activity.setBrowserContent(activeForm = { forms.available() }) {
                    AndroidView(factory = { native })
                }
                compose.waitForIdle()
                window.windowFocusChanged(true)
                compose.runOnIdle {
                    val root = activity.findViewById<ViewGroup>(android.R.id.content)
                    tab.lifecycle(true, true)
                    native.webViewClient.onPageStarted(native, address, null)
                    native.webViewClient.onPageCommitVisible(native, address)
                    assertNull(forms.offer)
                    native.webViewClient.onPageFinished(native, address)
                    val offer = requireNotNull(forms.offer)
                    assertEquals("https://lake.example:8443", offer.origin)
                    checkPrivateForm(root.getChildAt(0))
                    checkPrivateForm(native)
                    native.autofill(response)
                    assertEquals(0, driver.structures)
                    assertFalse(tab.edited)

                    tab.lifecycle(true, false)
                    assertTrue(forms.approve(offer))
                    assertFalse(forms.available())
                    tab.lifecycle(true, true)
                    assertTrue(forms.available())
                    assertEquals(View.IMPORTANT_FOR_AUTOFILL_YES, native.importantForAutofill)
                    native.autofill(response)
                    assertEquals(0, driver.fills)
                    captureForm(root, explicit = false)
                    assertEquals(1, driver.structures)
                    native.autofill(response)
                    assertEquals(1, driver.fills)
                    assertTrue(tab.edited)
                    native.webViewClient.onPageStarted(native, address, null)
                    assertEquals(1, manager.cancellations)
                    assertFalse(forms.approved)
                    native.webViewClient.onPageCommitVisible(native, address)
                    native.webViewClient.onPageFinished(native, address)
                    assertFalse(forms.approve(offer))
                    native.autofill(response)
                    checkPrivateForm(native)
                    assertTrue(forms.approve(requireNotNull(forms.offer)))
                    // Consent for a reload cannot release a prior response.
                    native.autofill(response)
                    assertEquals(1, driver.fills)
                    captureForm(root)
                    assertEquals(2, driver.structures)
                    tab.recover()
                    assertEquals(2, manager.cancellations)
                    assertNull(forms.offer)
                    native.autofill(response)
                    assertEquals(1, driver.fills)
                    tab.destroy()
                }
            }
        } finally {
            window.pause().stop().destroy()
        }
    }

    @Test
    fun leavingThePageOrChangingItsOriginWithdrawsPendingRequests() {
        val window = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            Session.open(folder.newFolder().path, null).use { core ->
                var primary = true
                var engineAddress = address
                val tab = create(core) { primary }
                val forms = tab.forms
                val activity = window.get()
                val native = ChromiumSurface(activity, forms)
                activity.setContentView(native)
                window.windowFocusChanged(true)
                tab.access.attach(native) { it == engineAddress }
                tab.lifecycle(true, true)
                tab.started()
                tab.committed(address, true)
                tab.finished(true)
                val offer = requireNotNull(forms.offer)
                assertTrue(forms.approve(offer))
                assertTrue(forms.provide(native))

                val sibling = ChromiumSurface(activity, forms)
                assertFalse(forms.provide(sibling))
                assertFalse(forms.accept(sibling))
                primary = false
                assertFalse(forms.accept(native))
                tab.lifecycle(true, false)
                primary = true
                tab.lifecycle(true, true)
                assertFalse(forms.approved)
                assertFalse(forms.accept(native))

                assertTrue(forms.approve(offer))
                assertTrue(forms.provide(native))
                engineAddress = "https://ridge.example/"
                assertFalse(forms.accept(native))
                assertNull(forms.offer)
                engineAddress = address + "?step=2"
                tab.committed(engineAddress, true, sameDocument = true)
                tab.finished(true)
                assertFalse(forms.approve(offer))
                val second = requireNotNull(forms.offer)
                assertTrue(forms.approve(second))
                assertTrue(forms.provide(native))
                tab.lifecycle(false, false)
                tab.lifecycle(true, true)
                assertFalse(forms.approved)
                assertFalse(forms.accept(native))

                tab.access.detach(native)
                tab.access.attach(sibling) { true }
                assertFalse(forms.approve(second))
                checkPrivateForm(native)
                checkPrivateForm(sibling)
                assertFalse(tab.edited)
                tab.destroy()
                native.destroy()
                sibling.destroy()
            }
        } finally {
            window.pause().stop().destroy()
        }
    }

    @Test
    fun localResultsErrorsInsecureAndSeparatePagesCannotBeApproved() {
        val window = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            Session.open(folder.newFolder().path, null).use { core ->
                val tab = create(core)
                val surface = View(window.get())
                tab.access.attach(surface) { true }
                tab.lifecycle(true, true)
                fun tryPage(url: String, share: Boolean, success: Boolean) {
                    tab.started()
                    tab.committed(url, share)
                    tab.finished(success)
                    assertNull(tab.forms.offer)
                }
                tryPage(address, true, false)
                tryPage(address, false, true)
                tryPage("http://lake.example:8443/path", true, true)
                tab.destroy()

                val store = MobileSites(core.mobileSiteId())
                val scope = MobilePartition("private", store)
                for ((engine, context, partition) in
                    listOf(
                        Triple(Engine.Gecko, "protected", null),
                        Triple(Engine.Gecko, scope.context, scope),
                        Triple(Engine.Chromium, null, scope),
                    )) {
                    val separate =
                        MobileTab(
                            core.sidebar().rows.single(),
                            engine,
                            { _, _ -> },
                            { _, _ -> },
                            if (partition == null) null else store,
                            privateContext = context,
                            partition = partition,
                            accessOwner = { true },
                        )
                    separate.access.attach(surface) { true }
                    separate.lifecycle(true, true)
                    separate.started()
                    separate.committed(address, true)
                    separate.finished(true)
                    assertEquals("https://lake.example:8443", separate.activeOrigin)
                    assertNull(separate.forms.offer)
                    separate.destroy()
                }
            }
        } finally {
            window.pause().stop().destroy()
        }
    }

    @Test
    fun theGeckoDelegateFollowsApprovalEvenWhenTheShieldIsOpen() {
        val window = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            Session.open(folder.newFolder().path, null).use { core ->
                val tab = create(core, Engine.Gecko)
                val view = GeckoSurface(window.get(), tab.forms)
                tab.access.attach(view) { it == address }
                tab.lifecycle(true, true)
                tab.started()
                tab.committed(address, true)
                tab.finished(true)
                assertFalse(view.autofillEnabled)
                tab.lifecycle(true, false)
                assertTrue(tab.forms.approve(requireNotNull(tab.forms.offer)))
                assertFalse(view.autofillEnabled)
                tab.lifecycle(true, true)
                assertTrue(view.autofillEnabled)
                tab.lifecycle(true, false)
                assertFalse(view.autofillEnabled)
                assertTrue(tab.forms.approved)
                tab.forms.revoke()
                tab.lifecycle(true, true)
                assertFalse(view.autofillEnabled)
                assertFalse(tab.forms.approved)
                tab.destroy()
            }
        } finally {
            window.pause().stop().destroy()
        }
    }

    @Test
    fun webViewSeparatesSitesAndCancelsPendingRequests() = checkSites(Engine.Chromium)

    @Test
    @Config(shadows = [FakeGeckoForms::class])
    fun geckoSeparatesSitesAndCancelsPendingRequests() = checkSites(Engine.Gecko)

    private fun checkSites(engine: Engine) {
        val window = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            Session.open(folder.newFolder().path, null).use { core ->
                val tab = create(core, engine)
                val forms = tab.forms
                val activity = window.get()
                val service =
                    Shadow.extract<FormService>(
                        activity.getSystemService(AutofillManager::class.java)
                    )
                val view =
                    if (engine == Engine.Gecko) GeckoSurface(activity, forms)
                    else ChromiumSurface(activity, forms)
                val fake = Shadow.extract<SyntheticFields>(view)
                activity.setContentView(view)
                window.windowFocusChanged(true)
                tab.access.attach(view) { it == fake.origin + "/login" }
                tab.lifecycle(true, true)
                fun load(host: String) {
                    tab.started()
                    fake.origin = "https://$host"
                    tab.committed(fake.origin + "/login", true)
                    tab.finished(true)
                    checkPrivateForm(view)
                    view.autofill(response)
                    assertEquals(0, fake.fills)
                    val offer = requireNotNull(forms.offer)
                    assertEquals(fake.origin, offer.origin)
                    assertTrue(forms.approve(offer))
                    // An app-wide response has no request on this document.
                    view.autofill(response)
                    assertEquals(0, fake.fills)
                    assertEquals(fake.origin, service.requestOrigin(view))
                }
                load("lake.example")
                load("ridge.test")
                assertEquals(1, service.cancellations)
                forms.scope = {
                    AutofillScope(
                        "",
                        2uL,
                        PasswordPolicy(PasswordState.RESTRICTED, PasswordReason.SUBSET),
                    )
                }
                view.autofill(response)
                assertFalse(forms.approved)
                assertNull(forms.offer)
                checkPrivateForm(view)
                assertEquals(2, service.cancellations)
                assertEquals(0, fake.fills)
                assertFalse(tab.edited)
                forms.scope = { unconfigured }
                assertTrue(forms.approve(requireNotNull(forms.offer)))
                assertEquals("https://ridge.test", service.requestOrigin(view))
                view.autofill(response)
                view.autofill(response)
                assertEquals(1, fake.fills)
                assertTrue(tab.edited)
                tab.destroy()
                if (view is WebView) view.destroy()
            }
        } finally {
            window.pause().stop().destroy()
        }
    }

    @Test
    fun privateGeckoStartsWithoutAnAutofillDelegate() {
        val window = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val view = GeckoSurface(window.get())
            assertFalse(view.autofillEnabled)
            checkPrivateForm(view)
            view.autofill(response)
        } finally {
            window.pause().stop().destroy()
        }
    }
}

internal val unconfigured =
    AutofillScope("", 1uL, PasswordPolicy(PasswordState.ELIGIBLE, PasswordReason.UNCONFIGURED))

// The shadows supply synthetic engine metadata. This tests the Android surfaces
// and structure writer, without claiming native engines report real sites correctly.
interface SyntheticFields {
    var origin: String
    var fills: Int

    fun write(structure: ViewStructure) {
        structure.setChildCount(1)
        structure.newChild(0).setWebDomain(origin)
    }
}

@Implements(WebView::class)
class FakeFormEngine : ShadowWebView(), SyntheticFields {
    override var origin = "https://lake.example"
    override var fills = 0
    var structures = 0

    @Implementation
    fun onProvideAutofillVirtualStructure(structure: ViewStructure, flags: Int) {
        structures++
        write(structure)
    }

    @Implementation
    fun autofill(values: SparseArray<AutofillValue>) {
        fills++
    }
}

@Implements(GeckoView::class, isInAndroidSdk = false)
class FakeGeckoForms : ShadowViewGroup(), SyntheticFields {
    override var origin = ""
    override var fills = 0

    @Implementation
    fun onProvideAutofillVirtualStructure(structure: ViewStructure, flags: Int) {
        write(structure)
    }

    @Implementation
    fun autofill(values: SparseArray<AutofillValue>) {
        fills++
    }
}

@Implements(AutofillManager::class)
class FormService : ShadowAutofillManager() {
    var cancellations = 0

    fun requestOrigin(view: View): String {
        val structure = captureForm(view)
        assertEquals(1, structure.childCount)
        val field = structure.getChildAt(0)
        return "${field.webScheme}://${field.webDomain}"
    }

    @Implementation
    fun cancel() {
        cancellations++
    }
}
