import SwiftUI
import UniformTypeIdentifiers
import WebKit

@MainActor
private enum WebFilters {
  static var cached: Task<WKContentRuleList, Error>?

  static func list() async throws -> WKContentRuleList {
    if let cached { return try await cached.value }
    let task = Task { @MainActor in
      let identifier = webkitFilterId()
      guard let store = WKContentRuleListStore.default() else {
        throw URLError(.cannotLoadFromNetwork)
      }
      if let saved = try? await store.contentRuleList(forIdentifier: identifier) {
        return saved
      }
      // Decompress the shared rule list only on a cache miss. The first
      // request, including in Preview, waits for WebKit to install it.
      let json = try await Task.detached(priority: .userInitiated) {
        guard let rules = webkitRequestRules() else { throw URLError(.cannotDecodeRawData) }
        return rules
      }.value
      return try await withCheckedThrowingContinuation { continuation in
        store.compileContentRuleList(forIdentifier: identifier, encodedContentRuleList: json) {
          rules, error in
          if let rules {
            continuation.resume(returning: rules)
          } else {
            continuation.resume(throwing: error ?? URLError(.cannotDecodeContentData))
          }
        }
      }
    }
    cached = task
    do { return try await task.value } catch {
      cached = nil
      throw error
    }
  }
}

/// Pages follow the system's light or dark setting. A look for Mellow sets
/// the style of the whole window, and pages would pick that up instead. The
/// window scene always has the system's own value.
private final class PageWebView: WKWebView {
  private weak var scene: UIWindowScene?
  private var changes: (any UITraitChangeRegistration)?

  override init(frame: CGRect, configuration: WKWebViewConfiguration) {
    super.init(frame: frame, configuration: configuration)
    // A page can start loading before SwiftUI puts it in a window.
    let scenes = UIApplication.shared.connectedScenes
    if let first = scenes.lazy.compactMap({ $0 as? UIWindowScene }).first { follow(first) }
  }

  required init?(coder: NSCoder) { fatalError("Pages are created in code.") }

  override func didMoveToWindow() {
    super.didMoveToWindow()
    // A tab in the background keeps following the scene it was last in.
    if let current = window?.windowScene { follow(current) }
  }

  private func follow(_ next: UIWindowScene) {
    guard next !== scene else { return }
    if let changes { scene?.unregisterForTraitChanges(changes) }
    scene = next
    overrideUserInterfaceStyle = next.traitCollection.userInterfaceStyle
    changes = next.registerForTraitChanges([UITraitUserInterfaceStyle.self]) {
      [weak self] (scene: UIWindowScene, _: UITraitCollection) in
      self?.overrideUserInterfaceStyle = scene.traitCollection.userInterfaceStyle
    }
  }
}

@MainActor
private final class EditListener: NSObject, WKScriptMessageHandler {
  weak var page: BrowserPage?
  init(_ page: BrowserPage) { self.page = page }

  static let observer = """
    (() => {
      let signalled = false;
      let acted = false;
      const interact = event => {
        if (!event.isTrusted || acted) return;
        acted = true;
        window.webkit.messageHandlers.edited.postMessage("interacted");
      };
      document.addEventListener("pointerdown", interact, true);
      document.addEventListener("keydown", interact, true);
      const mark = event => {
        if (!event.isTrusted || signalled) return;
        signalled = true;
        window.webkit.messageHandlers.edited.postMessage(true);
      };
      document.addEventListener("input", mark, true);
      document.addEventListener("change", mark, true);
      window.addEventListener("pageshow", event => {
        if (event.isTrusted && event.persisted && signalled)
          window.webkit.messageHandlers.edited.postMessage(true);
      }, true);
    })();
    """

  func userContentController(
    _ userContentController: WKUserContentController, didReceive message: WKScriptMessage
  ) {
    guard message.name == "edited" else { return }
    if message.body as? Bool == true { page?.input() }
    if message.body as? String == "interacted" { page?.document?.localAction() }
  }
}

@MainActor
private final class WebDriver: NSObject, PageDriver, WKNavigationDelegate, WKUIDelegate {
  let view: WKWebView
  private weak var browser: Browsing?
  private weak var page: BrowserPage?
  private var navigation = WebNavigation()
  private let downloads = WebDownloads()
  private let capture: WebCapture?
  private var changingToFile = false

  func webView(
    _ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
    initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
    decisionHandler: @escaping @MainActor @Sendable (WKPermissionDecision) -> Void
  ) {
    guard let capture, showing, documentToken != nil else {
      decisionHandler(.deny)
      return
    }
    capture.request(in: webView, for: origin, frame: frame, type: type, decide: decisionHandler)
  }

  func webView(
    _ webView: WKWebView, requestDeviceOrientationAndMotionPermissionFor origin: WKSecurityOrigin,
    initiatedByFrame frame: WKFrameInfo,
    decisionHandler: @escaping @MainActor @Sendable (WKPermissionDecision) -> Void
  ) {
    decisionHandler(.deny)
  }

  @available(iOS 27.0, *)
  func webView(
    _ webView: WKWebView, requestGeolocationPermissionFor origin: WKSecurityOrigin,
    initiatedByFrame frame: WKFrameInfo,
    decisionHandler: @escaping @MainActor @Sendable (WKPermissionDecision) -> Void
  ) {
    decisionHandler(.deny)
  }

  private func siteQuestion(
    _ kind: SiteQuestion.Kind, _ sender: WKWebView, _ frame: WKFrameInfo, _ message: String,
    initial: String? = nil, completion: @escaping @MainActor (String?) -> Void
  ) {
    let principal = frame.securityOrigin
    guard sender === view, frame.webView === sender, frame.isMainFrame, showing, let page,
      let browser, UIApplication.shared.applicationState == .active,
      let source = SiteQuestion.source(
        scheme: principal.`protocol`, host: principal.host, port: principal.port),
      let current = sender.url,
      pageDialog(page: current.absoluteString, source: source, message: "", initial: "") != nil
    else {
      completion(nil)
      return
    }
    browser.ask(kind, from: page, source: source, message: message, initial: initial ?? "") {
      [weak self] value in
      guard self?.showing == true, UIApplication.shared.applicationState == .active,
        self?.view.url == current
      else {
        completion(nil)
        return
      }
      completion(value)
    }
  }

  func webView(
    _ webView: WKWebView, runJavaScriptAlertPanelWithMessage message: String,
    initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor () -> Void
  ) {
    siteQuestion(.alert, webView, frame, message) { _ in completionHandler() }
  }

  func webView(
    _ webView: WKWebView, runJavaScriptConfirmPanelWithMessage message: String,
    initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor (Bool) -> Void
  ) {
    siteQuestion(.confirm, webView, frame, message) { completionHandler($0 != nil) }
  }

  func webView(
    _ webView: WKWebView, runJavaScriptTextInputPanelWithPrompt prompt: String,
    defaultText: String?,
    initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor (String?) -> Void
  ) {
    siteQuestion(
      .prompt, webView, frame, prompt, initial: defaultText, completion: completionHandler)
  }

  @available(iOS 18.4, *)
  func webView(
    _ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters,
    initiatedByFrame frame: WKFrameInfo,
    completionHandler: @escaping @MainActor @Sendable ([URL]?) -> Void
  ) {
    let principal = frame.securityOrigin
    guard !parameters.allowsDirectories, webView === view, frame.webView === webView,
      frame.isMainFrame, showing, let page, let browser,
      UIApplication.shared.applicationState == .active,
      let source = SiteQuestion.source(
        scheme: principal.`protocol`, host: principal.host, port: principal.port),
      let current = view.url, let url = webAddress(url: current.absoluteString), url.url == page.url
    else {
      completionHandler(nil)
      return
    }
    browser.requestFiles(from: page, source: source, multiple: parameters.allowsMultipleSelection) {
      [weak self] files in
      guard self?.showing == true, UIApplication.shared.applicationState == .active,
        self?.view.url == current
      else {
        completionHandler(nil)
        return
      }
      completionHandler(files)
    }
  }

  private func cancelRequests() {
    if let page { browser?.cancelRequests(from: page) }
  }

  private var canDownload: Bool {
    guard let page, let browser, showing, !downloads.busy,
      UIApplication.shared.applicationState == .active
    else { return false }
    return browser.acceptsFile(from: page)
  }

  private func receive(_ file: WKDownload) {
    downloads.attach(
      file, browser: browser, page: page,
      visible: showing && UIApplication.shared.applicationState == .active)
  }

  func webView(
    _ webView: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload
  ) {
    receive(download)
  }
  func webView(
    _ webView: WKWebView, navigationResponse: WKNavigationResponse, didBecome download: WKDownload
  ) {
    receive(download)
  }
  private var first: Task<Void, Never>?
  private var progress: NSKeyValueObservation?
  private var addressChanges: NSKeyValueObservation?
  private var titleChanges: NSKeyValueObservation?
  private var documentToken: UUID? { navigation.document }
  private var iconDocument: UUID?
  private var styled: UUID?
  private var styling: Task<Void, Never>?
  private var documentCheckPending = false
  private var ready = false
  private var queued: URL?
  private var showing = false
  private var suspended = false
  weak var mounted: UIView?

  init(_ page: BrowserPage, in browser: Browsing) {
    self.browser = browser
    self.page = page
    let config = WKWebViewConfiguration()
    config.websiteDataStore = browser.websiteData(for: page)
    let user = config.userContentController
    if page.preview {
      // Keep the isolated world alive for document checks and filtering,
      // without installing a message handler in a disposable Preview.
      user.addUserScript(
        WKUserScript(
          source: "globalThis.__mellowDocument = null;", injectionTime: .atDocumentStart,
          forMainFrameOnly: true, in: .defaultClient))
    } else {
      user.add(EditListener(page), contentWorld: .defaultClient, name: "edited")
      user.addUserScript(
        WKUserScript(
          source: EditListener.observer, injectionTime: .atDocumentStart, forMainFrameOnly: false,
          in: .defaultClient))
    }
    config.allowsInlineMediaPlayback = true
    config.preferences.isElementFullscreenEnabled = true
    config.preferences.javaScriptCanOpenWindowsAutomatically = false
    config.preferences.isFraudulentWebsiteWarningEnabled = true
    let web = PageWebView(frame: .zero, configuration: config)
    view = web
    capture = browser.separate || page.preview ? nil : WebCapture(web, page: page, in: browser)
    super.init()
    view.navigationDelegate = self
    view.uiDelegate = self
    view.allowsBackForwardNavigationGestures = true
    view.allowsLinkPreview = !page.preview && !browser.separate
    view.isInspectable = false
    progress = view.observe(\.estimatedProgress, options: [.new]) { [weak page] web, _ in
      let amount = web.estimatedProgress
      Task { @MainActor in page?.progress = amount }
    }
    addressChanges = view.observe(\.url, options: [.new]) { [weak self] _, _ in
      Task { @MainActor in self?.scheduleDocumentCheck() }
    }
    titleChanges = view.observe(\.title, options: [.new]) { [weak self] _, _ in
      Task { @MainActor in self?.scheduleDocumentCheck() }
    }
    load(page.url)
    first = Task { @MainActor [weak self] in
      do {
        let list = try await WebFilters.list()
        guard let self, self.page?.closed == false, !Task.isCancelled else { return }
        view.configuration.userContentController.add(list)
        ready = true
        if let queued { view.load(URLRequest(url: queued)) }
        queued = nil
      } catch {
        if !Task.isCancelled { self?.failed("Couldn’t start tracker blocking.") }
      }
    }
  }

  func load(_ address: String) {
    guard let valid = webAddress(url: address), let url = URL(string: valid.url) else { return }
    page?.failure = nil
    if ready { view.load(URLRequest(url: url)) } else { queued = url }
  }

  func back() {
    page?.document?.localAction()
    view.goBack()
  }
  func forward() {
    page?.document?.localAction()
    view.goForward()
  }
  func reload() {
    page?.document?.localAction()
    view.reload()
  }
  func stop() {
    queued = nil
    view.stopLoading()
    navigation.stop()
    resumeVisiblePage()
  }

  func find(_ text: String, reverse: Bool) {
    let config = WKFindConfiguration()
    config.backwards = reverse
    config.wraps = true
    view.find(text, configuration: config) { _ in }
  }

  func active(_ visible: Bool) {
    if visible != showing {
      showing = visible
      capture?.show(visible)
      if visible {
        scheduleDocumentCheck()
      } else {
        cancelRequests()
        view.closeAllMediaPresentations(completionHandler: nil)
      }
      updatePlayback()
    }
  }

  var fullScreen: Bool { view.fullscreenState != .notInFullscreen }

  func leaveFullScreen(_ completion: (@MainActor @Sendable () -> Void)?) {
    view.closeAllMediaPresentations(completionHandler: completion)
  }

  // WebKit balances suspend and resume requests. Send each change once,
  // or a page suspended twice stays silent after a single resume.
  func updatePlayback() {
    let suspend = !showing || page?.mediaSuspended == true
    guard suspend != suspended else { return }
    suspended = suspend
    view.setAllMediaPlaybackSuspended(suspend, completionHandler: nil)
  }

  func destroy() {
    cancelRequests()
    downloads.cancel()
    first?.cancel()
    styling?.cancel()
    styling = nil
    first = nil
    progress = nil
    addressChanges = nil
    titleChanges = nil
    navigation = WebNavigation()
    page = nil
    browser = nil
    view.navigationDelegate = nil
    view.uiDelegate = BlockCapture.shared
    capture?.detach()
    view.isHidden = true
    mounted = nil
    view.closeAllMediaPresentations(completionHandler: nil)
    view.stopLoading()
    view.pauseAllMediaPlayback()
    let user = view.configuration.userContentController
    user.removeScriptMessageHandler(forName: "edited", contentWorld: .defaultClient)
    user.removeAllUserScripts()
    user.removeAllContentRuleLists()
    view.removeFromSuperview()
  }

  private func failed(_ message: String) {
    capture?.leave()
    navigation.fail()
    cancelRequests()
    page?.failure = message
    page?.loading = false
    page?.committed = false
  }

  // WKWebView.url can also describe the start of an unrelated navigation.
  // Read the live location in the app's isolated world. A replacement page
  // has a different global object, even on a same-origin form submission.
  private func resumeVisiblePage() {
    guard !navigation.loading else { return }
    page?.loading = false
    if navigation.suspended != nil { observeDocument(resuming: true) }
  }

  private func currentEntry(for raw: String) -> WKBackForwardListItem? {
    guard let item = view.backForwardList.currentItem,
      let visible = webAddress(url: raw),
      webAddress(url: item.url.absoluteString)?.url == visible.url
    else { return nil }
    return item
  }

  private func observeDocument(install: Bool = false, resuming: Bool = false) {
    guard let token = resuming ? navigation.suspended : documentToken,
      resuming || page?.committed == true, page?.closed == false,
      page?.failure == nil
    else { return }
    let script =
      install
      ? "globalThis.__mellowDocument = '\(token.uuidString)'; location.href"
      : "globalThis.__mellowDocument === '\(token.uuidString)' ? location.href : null"
    view.evaluateJavaScript(script, in: nil, in: .defaultClient) { [weak self] result in
      guard let self, let page, !page.closed, page.failure == nil,
        case .success(let value) = result, let raw = value as? String,
        let url = webAddress(url: raw), let visible = view.url?.absoluteString,
        webAddress(url: visible)?.url == url.url
      else { return }
      if resuming {
        guard sameWebOrigin(first: page.url, second: url.url), navigation.resume(token) else {
          return
        }
        page.committed = true
      }
      guard documentToken == token, page.committed else { return }
      guard sameWebOrigin(first: page.url, second: url.url) else { return }
      navigation.record(currentEntry(for: raw), url: url.url, share: page.shareable)
      browser?.inPage(page, url: url.url, title: view.title)
      hideAds(token, address: raw)
      collectIcon(token, page: page, address: raw)
      history()
    }
  }

  private func hideAds(_ token: UUID, address: String) {
    guard styled != token, let origin = siteOrigin(page: address) else { return }
    styled = token
    styling?.cancel()
    styling = Task { @MainActor [weak self] in
      let style = await Task.detached(priority: .userInitiated) {
        webkitCosmeticStyle(url: origin)
      }.value
      guard !Task.isCancelled, let self, documentToken == token, let style, !style.isEmpty else {
        return
      }
      view.callAsyncJavaScript(
        WebCosmetics.install,
        arguments: [
          "expectedDocument": token.uuidString, "expectedOrigin": origin, "css": style,
        ], in: nil, in: .defaultClient, completionHandler: nil)
    }
  }

  private static let iconScript: String? = {
    guard let file = Bundle.main.url(forResource: "site-icon", withExtension: "js"),
      let code = try? String(contentsOf: file, encoding: .utf8)
    else { return nil }
    return code + """

      return await mellowIcon(() =>
        globalThis.__mellowDocument === expectedDocument && location.href === expectedURL);
      """
  }()

  private func collectIcon(_ token: UUID, page: BrowserPage, address: String) {
    guard showing, iconDocument != token, let browser, let script = Self.iconScript,
      let request = browser.icons.request(for: page, in: browser)
    else { return }
    iconDocument = token
    // Keep an address supplied by the page out of executable JavaScript.
    view.callAsyncJavaScript(
      script, arguments: ["expectedDocument": token.uuidString, "expectedURL": address],
      in: nil, in: .defaultClient
    ) { [weak self] result in
      guard let self, showing, documentToken == token, let current = self.browser,
        let visible = view.url?.absoluteString, webAddress(url: visible)?.url == request.url,
        case .success(let value) = result, let raster = value as? String
      else { return }
      current.icons.receive(raster, request: request, in: current)
    }
  }

  private func scheduleDocumentCheck() {
    guard !documentCheckPending, documentToken != nil || navigation.suspended != nil else { return }
    documentCheckPending = true
    Task { @MainActor [weak self] in
      guard let self else { return }
      documentCheckPending = false
      observeDocument(resuming: navigation.suspended != nil)
    }
  }

  private func history() {
    page?.back = view.canGoBack
    page?.forward = view.canGoForward
    page?.progress = view.estimatedProgress
  }

  private func activeLink(
    in web: WKWebView, to address: String, menu: Bool
  ) -> PageLink? {
    guard web === view, showing, documentToken != nil, let page, let browser,
      UIApplication.shared.applicationState == .active, let url = view.url?.absoluteString,
      webAddress(url: url)?.url == page.url
    else { return nil }
    return browser.pageLink(from: page, url: address, menu: menu)
  }

  func webView(
    _ webView: WKWebView, contextMenuConfigurationFor elementInfo: WKContextMenuElementInfo
  ) async -> UIContextMenuConfiguration? {
    guard let token = documentToken, let url = elementInfo.linkURL,
      let link = activeLink(in: webView, to: url.absoluteString, menu: true)
    else {
      // Returning nil would let WebKit offer its own preview and external actions.
      return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { _ in
        UIMenu(children: [])
      }
    }

    func action(
      _ label: String, _ symbol: String,
      perform: @escaping @MainActor (Browsing) -> Void
    ) -> UIAction {
      UIAction(title: label, image: UIImage(systemName: symbol)) { [weak self] _ in
        Task { @MainActor in
          guard let self, self.showing, self.documentToken == token, let browser = self.browser,
            UIApplication.shared.applicationState == .active,
            let current = self.view.url?.absoluteString,
            webAddress(url: current)?.url == link.document
          else { return }
          perform(browser)
        }
      }
    }
    let menu = UIMenu(
      title: link.address,
      children: [
        action("Open link in new tab", "plus.square") { $0.follow(link) },
        action("Open in background", "square.on.square") { $0.follow(link, background: true) },
        action("Copy link", "doc.on.doc") { browser in
          guard let address = browser.copyAddress(link) else { return }
          UIPasteboard.general.setItems(
            [[UTType.plainText.identifier: address]], options: [.localOnly: true])
        },
      ])
    return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { _ in menu }
  }

  func webView(
    _ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
    decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
  ) {
    guard let page, !page.closed, let raw = action.request.url?.absoluteString
    else {
      decisionHandler(.cancel)
      return
    }
    if action.shouldPerformDownload {
      let main = action.targetFrame?.isMainFrame ?? (action.navigationType == .linkActivated)
      changingToFile = main && canDownload && WebDownloads.permitted(action.request)
      decisionHandler(changingToFile ? .download : .cancel)
      return
    }
    let method = action.request.httpMethod
    let hasBody = action.request.httpBody != nil || action.request.httpBodyStream != nil
    guard let frame = action.targetFrame else {
      decisionHandler(.cancel)
      if action.navigationType == .linkActivated, method == "GET", !hasBody,
        let link = activeLink(in: webView, to: raw, menu: false)
      {
        browser?.follow(link)
      }
      return
    }
    if !frame.isMainFrame {
      let permitted = webAddress(url: raw) != nil || raw == "about:blank" || raw == "about:srcdoc"
      decisionHandler(permitted ? .allow : .cancel)
      return
    }
    changingToFile = false
    if [.linkActivated, .backForward, .reload].contains(action.navigationType) {
      page.document?.localAction()
    }
    decisionHandler(
      navigation.request(
        url: raw, method: method, hasBody: hasBody,
        traversal: action.navigationType == .backForward || action.navigationType == .reload)
        ? .allow : .cancel)
  }

  func webView(
    _ webView: WKWebView, decidePolicyFor response: WKNavigationResponse,
    decisionHandler: @escaping @MainActor (WKNavigationResponsePolicy) -> Void
  ) {
    let disposition = (response.response as? HTTPURLResponse)?.value(
      forHTTPHeaderField: "Content-Disposition")?.lowercased()
    if !response.canShowMIMEType
      || disposition?.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("attachment")
        == true
    {
      guard response.isForMainFrame, let url = response.response.url?.absoluteString,
        navigation.response(url: url)
      else {
        decisionHandler(.cancel)
        return
      }
      changingToFile = canDownload && navigation.permitsFile(url: url)
      let intercepted = navigation.interceptFile()
      decisionHandler(changingToFile ? .download : .cancel)
      if intercepted { resumeVisiblePage() }
      return
    }
    guard page != nil else {
      decisionHandler(.cancel)
      return
    }
    if response.isForMainFrame {
      guard let url = response.response.url?.absoluteString, navigation.response(url: url) else {
        decisionHandler(.cancel)
        return
      }
    }
    decisionHandler(.allow)
  }

  func webView(_ webView: WKWebView, didStartProvisionalNavigation slot: WKNavigation!) {
    navigation.start(slot)
    styling?.cancel()
    styled = nil
    capture?.leave()
    cancelRequests()
    page?.dialogsLeft = 3
    page?.loading = true
    page?.committed = false
    page?.failure = nil
  }

  func webView(
    _ webView: WKWebView, didReceiveServerRedirectForProvisionalNavigation slot: WKNavigation!
  ) {
    navigation.redirect(slot)
  }

  func webView(_ webView: WKWebView, didCommit slot: WKNavigation!) {
    guard let page, let url = webView.url?.absoluteString,
      let share = navigation.commit(slot, url: url, item: currentEntry(for: url))
    else { return }
    browser?.commit(page, url: url, share: share)
    observeDocument(install: true)
    history()
  }

  func webView(_ webView: WKWebView, didFinish slot: WKNavigation!) {
    guard navigation.end(slot, committed: true), let page else { return }
    history()
    browser?.finished(page, title: webView.title, success: true)
    scheduleDocumentCheck()
  }

  func webView(_ webView: WKWebView, didFail slot: WKNavigation!, withError error: Error) {
    guard navigation.end(slot, committed: true) else { return }
    let code = (error as NSError).code
    if code == NSURLErrorCancelled || (changingToFile && code == 102) {
      page?.loading = false
      return
    }
    failed("This page couldn’t load.")
  }

  func webView(
    _ webView: WKWebView, didFailProvisionalNavigation slot: WKNavigation!, withError error: Error
  ) {
    guard navigation.end(slot, committed: false) else { return }
    let code = (error as NSError).code
    if code == NSURLErrorCancelled || (changingToFile && code == 102) {
      resumeVisiblePage()
      return
    }
    failed("Couldn’t reach this site.")
  }

  func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
    downloads.cancel()
    failed("WebKit stopped. Reload this page to try again.")
  }
}

/// One shell mount per pane. The WKWebView can outlive a mount or change
/// panes without a new navigation or a reset of its back stack.
struct WebSurface: UIViewRepresentable {
  // WebKit can swap its view for a placeholder during native fullscreen.
  // Keep the owner so locking or replacing a pane still ends presentation.
  private final class Mount: UIView {
    weak var owner: WebDriver?
  }

  let page: BrowserPage
  let browser: Browsing

  func makeUIView(context: Context) -> UIView {
    let mount = Mount()
    guard !page.closed else { return mount }
    let driver = (page.driver as? WebDriver) ?? WebDriver(page, in: browser)
    page.driver = driver
    mount.owner = driver
    driver.mounted = mount
    let web = driver.view
    web.removeFromSuperview()
    web.frame = mount.bounds
    web.autoresizingMask = [.flexibleWidth, .flexibleHeight]
    mount.addSubview(web)
    driver.active(browser.canPresent(page, foreground: context.environment.scenePhase == .active))
    // A new web view starts hidden, so it may still need its first suspension.
    driver.updatePlayback()
    return mount
  }

  func updateUIView(_ uiView: UIView, context: Context) {}
  static func dismantleUIView(_ uiView: UIView, coordinator: ()) {
    guard let driver = (uiView as? Mount)?.owner, driver.mounted === uiView else { return }
    driver.mounted = nil
    driver.active(false)
    if driver.view.superview === uiView { driver.view.removeFromSuperview() }
  }
}
