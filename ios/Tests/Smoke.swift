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
    print("Swift session checks passed")
  }
}
