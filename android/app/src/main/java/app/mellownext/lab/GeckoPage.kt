package app.mellownext.lab

import android.content.Context
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import app.mellownext.core.webAddress
import org.mozilla.geckoview.*

/** A session remains alive when its TextureView leaves the composition. */
internal class GeckoPage(private val page: MobileTab, private val blocker: Blocker) : NativePage {
    private val privateContext = page.privateContext
    private val session =
        GeckoSession(
            GeckoSessionSettings.Builder()
                .contextId(privateContext ?: requireNotNull(page.sites).gecko)
                .usePrivateMode(privateContext != null)
                .suspendMediaWhenInactive(true)
                .useTrackingProtection(
                    privateContext != null || !(blocker.running && blocker.ready)
                )
                .build()
        )
    private var screen: GeckoView? = null
    private var closed = false
    private var opened = false
    private var active = false
    private var focused = false
    private var typed: String? = page.url
    private var proof: String? = null
    private var location: String? = null
    private var share = false
    private var success = false
    private var name: String? = null

    init {
        page.partition?.let { scope ->
            check(privateContext == scope.context)
            val storage = blocker.runtime.storageController
            scope.erase = { storage.clearDataForSessionContext(scope.context) }
        }
        session.navigationDelegate = Navigation()
        session.contentDelegate = Content()
        session.progressDelegate = Progress()
    }

    private fun stopped() {
        if (closed) return
        page.failure = "Gecko stopped."
        page.finished(false)
        close()
    }

    private fun GeckoSession.valid() = this === session && !closed && page.alive

    private inner class Navigation : GeckoSession.NavigationDelegate {
        override fun onLoadRequest(
            session: GeckoSession,
            request: GeckoSession.NavigationDelegate.LoadRequest,
        ): GeckoResult<AllowOrDeny> {
            if (!session.valid() || webAddress(request.uri) == null)
                return GeckoResult.fromValue(AllowOrDeny.DENY)
            if (request.target == GeckoSession.NavigationDelegate.TARGET_WINDOW_NEW) {
                if (request.hasUserGesture) page.openLink(request.uri)
                return GeckoResult.fromValue(AllowOrDeny.DENY)
            }
            return GeckoResult.fromValue(AllowOrDeny.ALLOW)
        }

        override fun onLocationChange(
            session: GeckoSession,
            url: String?,
            perms: List<GeckoSession.PermissionDelegate.ContentPermission>,
            hasUserGesture: Boolean,
        ) {
            if (!session.valid() || url == null) return
            val next = webAddress(url)?.url ?: return
            val anchor = location?.substringBefore('#') == next.substringBefore('#')
            share = (share && anchor) || proof == next || typed == next
            typed = null
            location = next
            page.committed(next, share)
            if (!page.loading && share) page.finished(true)
        }

        override fun onCanGoBack(session: GeckoSession, canGoBack: Boolean) {
            if (session.valid()) page.back = canGoBack
        }

        override fun onCanGoForward(session: GeckoSession, canGoForward: Boolean) {
            if (session.valid()) page.forward = canGoForward
        }

        override fun onLoadError(
            session: GeckoSession,
            url: String?,
            error: WebRequestError,
        ): GeckoResult<String>? {
            if (session.valid()) {
                page.failure =
                    when (error.code) {
                        WebRequestError.ERROR_UNKNOWN_HOST -> "Couldn’t find this site."
                        WebRequestError.ERROR_SECURITY_BAD_CERT,
                        WebRequestError.ERROR_BAD_HSTS_CERT -> "The site’s certificate is invalid."
                        WebRequestError.ERROR_CONNECTION_REFUSED ->
                            "This site refused the connection."
                        else -> "This page couldn’t load."
                    }
                page.finished(false)
            }
            return null
        }
    }

    private inner class Progress : GeckoSession.ProgressDelegate {
        override fun onPageStart(session: GeckoSession, url: String) {
            if (!session.valid()) return
            proof = null
            location = null
            name = null
            share = false
            success = false
            page.started()
        }

        override fun onProgressChange(session: GeckoSession, progress: Int) {
            if (session.valid()) page.progress = progress
        }

        override fun onPageStop(session: GeckoSession, success: Boolean) {
            if (!session.valid()) return
            this@GeckoPage.success = success && page.failure == null
            page.finished(this@GeckoPage.success)
        }
    }

    private inner class Content : GeckoSession.ContentDelegate {
        override fun onTitleChange(session: GeckoSession, title: String?) {
            if (!session.valid()) return
            name = title
            location?.let { page.named(it, title) }
        }

        override fun onExternalResponse(session: GeckoSession, response: WebResponse) {
            val files = page.downloads
            if (session.valid() && files != null) files.offer(page, response)
            else runCatching { response.body?.close() }
        }

        override fun onCrash(session: GeckoSession) = stopped()

        override fun onKill(session: GeckoSession) = stopped()
    }

    private inner class Method : WebExtension.MessageDelegate {
        override fun onMessage(
            nativeApp: String,
            message: Any,
            sender: WebExtension.MessageSender,
        ): GeckoResult<Any>? {
            if (
                !session.valid() ||
                    nativeApp != "mellow_navigation" ||
                    sender.session !== session ||
                    !sender.isTopLevel ||
                    sender.environmentType != WebExtension.MessageSender.ENV_TYPE_CONTENT_SCRIPT
            )
                return null
            val source = webAddress(sender.url)?.url ?: return null
            if (
                message is String &&
                    page.icon == null &&
                    source == location &&
                    share &&
                    proof == source
            ) {
                readGeckoIcon(message)?.let { page.receivedIcon(source, it) }
            }
            when (message) {
                "edited" -> if (source == location) page.userInput()
                "get" -> {
                    proof = source
                    if (location == source && !share && page.failure == null) {
                        share = true
                        page.committed(source, true)
                        page.named(source, name)
                        if (success) page.finished(true)
                    }
                }
            }
            return null
        }
    }

    private fun open(addon: WebExtension?) {
        if (closed || !page.alive || session.isOpen) return
        if (privateContext == null && addon != null)
            session.webExtensionController.setMessageDelegate(addon, Method(), "mellow_navigation")
        session.open(blocker.runtime)
        if (privateContext == null) blocker.attach(session)
        screen?.setSession(session)
        session.setActive(active)
        if (focused && privateContext == null) blocker.activate(session)
        session.loadUri(typed ?: page.url)
    }

    override fun attach(context: Context): View {
        check(!closed)
        if (page.sites != null && session.promptDelegate == null) {
            session.promptDelegate =
                GeckoQuestions(page, GeckoHeadings(context), context.applicationContext) {
                    it.valid()
                }
        }
        val view =
            object : GeckoView(context) {
                override fun onCreateInputConnection(outAttrs: EditorInfo) =
                    super.onCreateInputConnection(outAttrs).observeInput(page)

                override fun dispatchKeyEvent(event: KeyEvent): Boolean {
                    event.observeInput(page)
                    return super.dispatchKeyEvent(event)
                }
            }
        view.setViewBackend(GeckoView.BACKEND_TEXTURE_VIEW)
        screen?.releaseSession()
        screen = view
        if (!opened) {
            opened = true
            if (privateContext == null) blocker.navigation.accept({ open(it) }, { open(null) })
            else
                blocker.runtime.inspectPrivateExtensions { safe ->
                    if (!closed && page.alive) {
                        if (safe) runCatching { open(null) }.onFailure { stopped() }
                        else {
                            page.failure =
                                "Couldn’t confirm that extensions stay out of private GeckoView tabs."
                            page.finished(false)
                            close()
                        }
                    }
                }
        } else if (session.isOpen) view.setSession(session)
        return view
    }

    override fun release(view: View) {
        if (screen !== view) return
        screen?.releaseSession()
        screen = null
        page.lifecycle(false, false)
    }

    override fun present(visible: Boolean, focused: Boolean) {
        if (closed) return
        if (active != visible && session.isOpen) session.setActive(visible)
        active = visible
        if (this.focused != focused && session.isOpen) {
            if (focused && privateContext == null) blocker.activate(session)
            session.setFocused(focused)
        }
        this.focused = focused
    }

    override fun go(url: String) {
        val dest = webAddress(url) ?: return
        typed = dest.url
        if (session.isOpen) session.loadUri(dest.url)
    }

    override fun stop() {
        if (session.isOpen) session.stop()
        page.loading = false
    }

    override fun reload() {
        if (session.isOpen) session.reload()
    }

    override fun back() {
        if (session.isOpen) session.goBack()
    }

    override fun forward() {
        if (session.isOpen) session.goForward()
    }

    override fun find(text: String, backward: Boolean) {
        if (!session.isOpen) return
        if (text.isBlank()) session.finder.clear()
        else {
            session.finder.displayFlags = GeckoSession.FINDER_DISPLAY_HIGHLIGHT_ALL
            session.finder.find(
                text,
                if (backward) GeckoSession.FINDER_FIND_BACKWARDS
                else GeckoSession.FINDER_FIND_FORWARD,
            )
        }
        page.findText = text
    }

    override fun close() {
        if (closed) return
        closed = true
        page.questions.cancel()
        page.uploads.close()
        session.promptDelegate = null
        screen?.releaseSession()
        screen = null
        if (privateContext == null) blocker.detach(session)
        if (session.isOpen) session.close()
        if (privateContext != null && page.partition == null)
            blocker.runtime.storageController.clearDataForSessionContext(privateContext)
    }
}
