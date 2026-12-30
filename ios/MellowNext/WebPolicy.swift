import Foundation

/// WebKit runs this in Mellow's isolated world. All list data is passed
/// as CSS through callAsyncJavaScript arguments, never as executable text.
enum WebCosmetics {
  static let install = """
    if (globalThis.__mellowDocument !== expectedDocument || location.origin !== expectedOrigin)
      return false;
    let sheet = globalThis.__mellowStyle;
    if (!sheet) {
      sheet = new CSSStyleSheet();
      globalThis.__mellowStyle = sheet;
    }
    sheet.replaceSync(css);
    if (!document.adoptedStyleSheets.includes(sheet))
      document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
    return true;
    """
}

/// Bind the main frame's request method to its provisional navigation. An
/// incoming policy decision can precede the previous load's last callback.
struct WebNavigation {
  private struct Request {
    let url: String
    let get: Bool
    let traversal: Bool
  }

  private struct Load {
    let slot: AnyObject?
    let request: Request?
    var redirected = false
    var response: String?
    var committed = false

    func permits(_ url: String) -> Bool {
      guard let request, request.get, response == nil || response == url else { return false }
      return request.url == url || (redirected && response == url)
    }
  }

  // Back can restore a redirected POST as a bodyless request. Only the
  // original history entry can authorize the restored address, even when
  // another visit used the very same URL. Let WebKit own entry lifetimes.
  private struct Visit {
    weak var item: AnyObject?
    let address: String
  }

  private var shared: [Visit] = []
  private var pending: Request?
  private var load: Load?

  // Only a commit replaces the current document. Hide its token while a
  // navigation is pending. A stopped load or attachment can leave the old
  // document in the view, including unsaved edits and its original method.
  private(set) var document: UUID?
  private var previous: UUID?
  var suspended: UUID? { load == nil ? previous : nil }
  var loading: Bool { load != nil }

  private static func address(_ raw: String) -> String? {
    guard let url = webAddress(url: raw)?.url else { return nil }
    return String(url.prefix(while: { $0 != "#" }))
  }

  mutating func request(url: String, method: String?, hasBody: Bool, traversal: Bool = false)
    -> Bool
  {
    guard let address = Self.address(url) else { return false }
    pending = Request(url: address, get: method == "GET" && !hasBody, traversal: traversal)
    return true
  }

  mutating func start(_ slot: AnyObject?) {
    if let document { previous = document }
    document = nil
    load = Load(slot: slot, request: pending)
    pending = nil
  }

  mutating func redirect(_ slot: AnyObject?) {
    guard let current = load, current.slot === slot, !current.committed else { return }
    load?.redirected = true
    load?.response = nil
  }

  mutating func response(url: String) -> Bool {
    guard let address = Self.address(url) else { return false }
    if load?.committed == false { load?.response = address }
    return true
  }

  func permitsFile(url: String) -> Bool {
    guard let load, !load.committed, load.request?.traversal == false,
      let address = Self.address(url)
    else { return false }
    return load.permits(address)
  }

  mutating func record(_ item: AnyObject?, url: String, share: Bool) {
    guard let item else { return }
    shared.removeAll { $0.item == nil || $0.item === item }
    if share, let address = Self.address(url) {
      if shared.count >= 128 { shared.removeFirst() }
      shared.append(Visit(item: item, address: address))
    }
  }

  /// nil means that this callback no longer belongs to the displayed load.
  /// A false result still commits the page locally.
  mutating func commit(_ slot: AnyObject?, url: String, item: AnyObject? = nil) -> Bool? {
    guard let current = load, current.slot === slot, !current.committed else { return nil }
    load?.committed = true
    previous = nil
    document = UUID()
    let share =
      Self.address(url).map { address in
        guard current.permits(address) else { return false }
        guard current.request?.traversal == true else { return true }
        guard let item else { return false }
        return shared.contains { $0.item === item && $0.address == address }
      } ?? false
    record(item, url: url, share: share)
    return share
  }

  mutating func stop() {
    load = nil
    pending = nil
  }

  /// A failure hides the page, so its document can't resume. WebKit keeps
  /// the back list, and `shared` must still describe the entries in it.
  mutating func fail() {
    stop()
    document = nil
    previous = nil
  }

  mutating func interceptFile() -> Bool {
    guard load?.committed == false else { return false }
    load = nil
    return true
  }

  /// Require the app's document marker in WebKit's isolated world. The
  /// displayed address by itself cannot distinguish a same-URL replacement.
  mutating func resume(_ marker: UUID) -> Bool {
    guard load == nil, suspended == marker else { return false }
    document = marker
    previous = nil
    return true
  }

  mutating func end(_ slot: AnyObject?, committed: Bool) -> Bool {
    guard let current = load, current.slot === slot, current.committed == committed else {
      return false
    }
    load = nil
    return true
  }
}
