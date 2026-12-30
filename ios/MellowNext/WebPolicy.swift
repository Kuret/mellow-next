import Foundation

/// WebKit's if-domain refers to the document that initiated a request. To filter the resource
/// itself, anchor url-filter at the start of its host and match complete DNS labels.
enum WebRules {
  static func pattern(for host: String) -> String {
    let literal = host.replacingOccurrences(of: ".", with: "\\.")
    return "^https?://([^/:?#@]+\\.)?" + literal + "\\.?[:/]"
  }

  static func encoded(_ hosts: [String]) throws -> String {
    let resources = ["image", "style-sheet", "script", "font", "raw", "media"]
    let rules = hosts.map { host -> [String: Any] in
      let trigger: [String: Any] = [
        "url-filter": pattern(for: host),
        "url-filter-is-case-sensitive": true, "resource-type": resources,
      ]
      return ["trigger": trigger, "action": ["type": "block"]]
    }
    let bytes = try JSONSerialization.data(
      withJSONObject: rules, options: [.sortedKeys, .withoutEscapingSlashes])
    return String(decoding: bytes, as: UTF8.self)
  }
}

/// Bind the main frame's request method to its provisional navigation. An
/// incoming policy decision can precede the previous load's last callback.
struct WebNavigation {
  private struct Request {
    let url: String
    let get: Bool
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

  private var pending: Request?
  private var load: Load?

  private static func address(_ raw: String) -> String? {
    guard let url = webAddress(url: raw)?.url else { return nil }
    return String(url.prefix(while: { $0 != "#" }))
  }

  mutating func request(url: String, method: String?, hasBody: Bool) -> Bool {
    guard let address = Self.address(url) else { return false }
    pending = Request(url: address, get: method == "GET" && !hasBody)
    return true
  }

  mutating func start(_ slot: AnyObject?) {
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
    guard let load, !load.committed, let address = Self.address(url) else { return false }
    return load.permits(address)
  }

  /// nil means that this callback no longer belongs to the displayed load.
  /// A false result still commits the page locally.
  mutating func commit(_ slot: AnyObject?, url: String) -> Bool? {
    guard let current = load, current.slot === slot, !current.committed else { return nil }
    load?.committed = true
    return Self.address(url).map(current.permits) ?? false
  }

  mutating func end(_ slot: AnyObject?, committed: Bool) -> Bool {
    guard let current = load, current.slot === slot, current.committed == committed else {
      return false
    }
    load = nil
    return true
  }
}
