import Foundation

/// A pending response belongs only to one live WebKit page. Release the
/// completion before invoking it, including on cancellation and teardown.
@MainActor
final class SiteQuestion: Identifiable {
  enum Kind { case alert, confirm, prompt }

  let id = UUID()
  let owner: UUID
  let document: String
  let kind: Kind
  let text: DialogText
  private var handler: (@MainActor (String?) -> Void)?

  fileprivate init(
    page: BrowserPage, kind: Kind, text: DialogText,
    completion: @escaping @MainActor (String?) -> Void
  ) {
    owner = page.key
    document = page.url
    self.kind = kind
    self.text = text
    handler = completion
  }

  fileprivate func finish(_ value: String?) {
    let action = handler
    handler = nil
    action?(value)
  }

  // WKSecurityOrigin reports zero if the protocol's default port is used.
  static func source(scheme: String, host: String, port: Int) -> String? {
    guard scheme == "https" || scheme == "http", !host.isEmpty, (0...65535).contains(port),
      host.utf8.count <= 1024,
      host.rangeOfCharacter(
        from: CharacterSet(charactersIn: "/?#@\\%").union(.whitespacesAndNewlines)) == nil
    else { return nil }
    let name = host.contains(":") && !host.hasPrefix("[") ? "[\(host)]" : host
    let suffix = port == 0 ? "" : ":\(port)"
    return webAddress(url: "\(scheme)://\(name)\(suffix)")?.url
  }

  func valid(_ value: String) -> Bool {
    (kind == .prompt || value.isEmpty) && value.utf8.count <= 4096 && validPageReply(value: value)
  }
}

extension Browsing {
  func canAsk(_ page: BrowserPage) -> Bool {
    active === page && fullScreenPage == nil && page.committed && page.failure == nil
      && !page.closed && !page.preview
      && !page.local && !protectedSpace && !side.locked && !reveal && download == nil
      && access?.isolated == nil && access?.child == nil && access?.prompt == nil
      && preview == nil && sheet == nil && message == nil
  }

  func ask(
    _ kind: SiteQuestion.Kind, from page: BrowserPage, source: String, message: String,
    initial: String = "", completion: @escaping @MainActor (String?) -> Void
  ) {
    guard capture.prompt == nil, question == nil, upload == nil, canAsk(page), page.dialogsLeft > 0,
      message.utf8.count <= 8192,
      source.utf8.count <= 8192, initial.utf8.count <= 4096, kind == .prompt || initial.isEmpty,
      let text = pageDialog(page: page.url, source: source, message: message, initial: initial)
    else {
      completion(nil)
      return
    }
    page.dialogsLeft -= 1
    question = SiteQuestion(page: page, kind: kind, text: text, completion: completion)
  }

  func answer(_ prompt: SiteQuestion, value: String?) {
    guard question === prompt else { return }
    if let value, !prompt.valid(value) { return }
    var reply: String?
    if let page = active, page.key == prompt.owner, page.url == prompt.document,
      canAsk(page)
    {
      reply = value
    }
    if reply == nil {
      pages.values.first(where: { $0.key == prompt.owner })?.dialogsLeft = 0
    }
    question = nil
    prompt.finish(reply)
  }

  func cancelQuestion(from page: BrowserPage? = nil) {
    guard let prompt = question, page == nil || page?.key == prompt.owner else { return }
    answer(prompt, value: nil)
  }
}
