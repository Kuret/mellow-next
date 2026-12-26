import Foundation

@main
struct BindingSmoke {
  static func main() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let session = try Session.open(directory: directory.path, profile: nil)
    let tab = try session.perform(action: .newTab, selected: "", value: "")
    _ = try session.perform(action: .rename, selected: tab, value: "Sample")
    _ = try session.perform(action: .tabEngine, selected: tab, value: "")
    precondition(session.sidebar().rows.first?.requested == "Chromium")
    let page = try session.page(isolated: false)
    precondition(session.evidence(id: page.id) != nil)
    try session.lock()
    precondition(session.sidebar().rows.isEmpty)
    try session.unlock()
    precondition(session.evidence(id: page.id) == nil)
    precondition(session.sidebar().rows.first?.title == "Sample")
    _ = try session.perform(action: .close, selected: tab, value: "")
    precondition(session.sidebar().rows.isEmpty)
    do {
      _ = try Session.importProfile(directory: directory.path, data: Data("invalid".utf8))
      fatalError("Invalid profile accepted")
    } catch {}
    let bytes = try Data(contentsOf: directory.appendingPathComponent("local.mellow.json"))
    var profile = try JSONSerialization.jsonObject(with: bytes) as! [String: Any]
    var binding = profile["binding"] as! [String: Any]
    binding["device"] = UUID().uuidString.lowercased()
    profile["binding"] = binding
    profile["token"] = String(repeating: "A", count: 43)
    let paired = try Session.importProfile(
      directory: directory.path, data: JSONSerialization.data(withJSONObject: profile))
    precondition(paired.sidebar().paired)
    let first = try paired.perform(action: .newTab, selected: "", value: "")
    let second = try paired.perform(action: .newTab, selected: "", value: "")
    _ = try paired.perform(action: .split, selected: first, value: "")
    let ids = try paired.paneIds(selected: second)
    precondition(ids == [first, second])
    _ = try paired.perform(action: .swap, selected: first, value: "")
    let swapped = try paired.paneIds(selected: first)
    precondition(swapped == [second, first])
    precondition(paired.sidebar().rows.first?.paneIndex == 1)
    precondition(session.sidebar().rows.isEmpty)
    print("Swift session checks passed")
  }
}
