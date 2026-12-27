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

/// Track only the main frame. Neither a form result nor a late response from
/// another request may be treated as a fresh, shareable navigation.
struct WebNavigation {
  private var allowed: String?
  private var confirmed: String?
  private var share = false
  var permitsFile: Bool { share && allowed != nil }

  mutating func request(url: String, method: String?, hasBody: Bool) -> Bool {
    guard let dest = webAddress(url: url) else { return false }
    allowed = dest.url
    confirmed = nil
    share = method == "GET" && !hasBody
    return true
  }

  mutating func response(url: String) -> Bool {
    guard let dest = webAddress(url: url) else { return false }
    if allowed == nil { share = false }
    confirmed = dest.url
    return true
  }

  mutating func commit(url: String) -> Bool {
    defer { self = Self() }
    guard share, let dest = webAddress(url: url) else { return false }
    // A redirect can have a different destination, but needs a matching response.
    let expected = confirmed ?? allowed
    return expected?.split(separator: "#").first == dest.url.split(separator: "#").first
  }
}
