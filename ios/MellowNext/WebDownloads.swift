import WebKit

/// One WKDownload per driver, with a second identity check in the browser
/// before presenting a prompt. Neither the request nor its cookies are copied.
@MainActor
final class WebDownloads: NSObject, WKDownloadDelegate {
  private weak var browser: Browsing?
  private weak var page: BrowserPage?
  private var current: WKDownload?
  private weak var offered: FileDownload?
  private var watch: Task<Void, Never>?
  var busy: Bool { current != nil }

  static func permitted(_ request: URLRequest?) -> Bool {
    guard let request, let url = request.url?.absoluteString,
      request.httpMethod == "GET", request.httpBody == nil, request.httpBodyStream == nil
    else { return false }
    return webAddress(url: url) != nil
  }

  func attach(_ download: WKDownload, browser: Browsing?, page: BrowserPage?, visible: Bool) {
    guard current == nil, visible, let browser, let page,
      Self.permitted(download.originalRequest), browser.acceptsFile(from: page)
    else {
      download.cancel { _ in }
      return
    }
    self.browser = browser
    self.page = page
    current = download
    page.loading = false
    download.delegate = self
    watch = Task { @MainActor [weak self, weak download] in
      let now = ContinuousClock.now
      while !Task.isCancelled {
        try? await Task.sleep(for: .milliseconds(180))
        guard !Task.isCancelled, let self, let download, current === download else { return }
        if let file = offered, file.phase == .receiving {
          let progress = download.progress
          if progress.totalUnitCount > Int64(file.info.maxBytes)
            || !file.progress(progress.completedUnitCount)
          {
            fail("This download exceeded the allowed size.")
            return
          }
        } else if now.duration(to: .now) > .seconds(90) {
          fail("The download expired. Open the link again to retry.")
          return
        }
      }
    }
  }

  private func clear() {
    current?.delegate = nil
    current = nil
    offered = nil
    watch?.cancel()
    watch = nil
    browser = nil
    page = nil
  }

  private func cancelCurrent() {
    let task = current
    clear()
    task?.cancel { _ in }
  }

  func cancel() {
    if let offered, browser?.download === offered { browser?.dismissDownload(offered) }
    if current != nil { cancelCurrent() }
  }

  private func fail(_ message: String) {
    let owner = browser
    let notify = owner?.download === offered
    cancel()
    if notify { owner?.message = message }
  }

  func download(
    _ download: WKDownload, decideDestinationUsing response: URLResponse, suggestedFilename: String,
    completionHandler reply: @escaping @MainActor (URL?) -> Void
  ) {
    guard current === download, offered == nil, let browser, let page,
      browser.acceptsFile(from: page),
      let http = response as? HTTPURLResponse,
      let url = http.url?.absoluteString
    else {
      reply(nil)
      if current === download { clear() }
      return
    }
    let encoded =
      (http.value(forHTTPHeaderField: "Content-Encoding") ?? "identity").lowercased() != "identity"
    let bytes = http.expectedContentLength
    if bytes > 512 * 1024 * 1024 {
      reply(nil)
      clear()
      browser.message = "This file exceeds the 512 MiB download limit."
      return
    }
    let expected: Int64? = (encoded || bytes < 0) ? nil : bytes
    guard
      let file = FileDownload(
        owner: page.key, url: url, suggested: suggestedFilename, status: http.statusCode,
        expected: expected,
        start: { [weak self, weak download] path in
          if path == nil, self?.current === download { self?.clear() }
          reply(path)
        },
        stop: { [weak self, weak download] in
          if self?.current === download { self?.cancelCurrent() }
        })
    else {
      reply(nil)
      clear()
      browser.message = "This response can’t be saved."
      return
    }
    offered = file
    browser.download = file
  }

  func download(
    _ download: WKDownload, willPerformHTTPRedirection response: HTTPURLResponse,
    newRequest request: URLRequest,
    decisionHandler: @escaping @MainActor (WKDownload.RedirectPolicy) -> Void
  ) {
    decisionHandler(current === download && Self.permitted(request) ? .allow : .cancel)
  }

  func downloadDidFinish(_ download: WKDownload) {
    guard current === download else { return }
    let owner = browser
    let file = offered
    clear()
    guard let file, let owner, owner.download === file else { return }
    do { try file.finish() } catch {
      owner.dismissDownload(file, message: "Couldn’t verify the downloaded file.")
    }
  }

  func download(_ download: WKDownload, didFailWithError error: Error, resumeData: Data?) {
    guard current === download else { return }
    fail("The download was interrupted.")
  }
}
