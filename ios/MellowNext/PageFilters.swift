import Foundation
import Observation

/// WebKit stores a compiled list under a name. Each name carries its whole
/// set, so a set that was only partly compiled never counts as complete.
enum RuleSets {
  private static let start = "mellow-"

  static func names(_ lists: [String]) -> [String] {
    // FNV-1a. This only groups names that also carry their full digest.
    var hash: UInt64 = 0xcbf2_9ce4_8422_2325
    for byte in lists.joined().utf8 { hash = (hash ^ UInt64(byte)) &* 0x0000_0100_0000_01b3 }
    let digits = String(hash, radix: 16)
    let group = String(repeating: "0", count: 16 - digits.count) + digits
    return lists.enumerated().map { "\(start)\(group)-\(lists.count)-\($0.offset)-\($0.element)" }
  }

  static func complete(_ known: [String]) -> [[String]] {
    var sets = [String: [Int: String]]()
    for name in known where name.hasPrefix(start) {
      let parts = name.split(separator: "-", omittingEmptySubsequences: false)
      guard parts.count == 5, parts[1].count == 16, parts[4].count == 64,
        let count = Int(parts[2]), let index = Int(parts[3]), (0..<count).contains(index)
      else { continue }
      sets["\(parts[1])-\(count)", default: [:]][index] = name
    }
    return sets.sorted { $0.key < $1.key }.compactMap { key, lists in
      guard key.hasSuffix("-\(lists.count)") else { return nil }
      return lists.sorted { $0.key < $1.key }.map(\.value)
    }
  }

  /// Lists of earlier sets and of earlier versions of this app.
  static func surplus(_ known: [String], keeping names: [String]) -> [String] {
    known.filter { $0.hasPrefix(start) && !names.contains($0) }
  }
}

/// What the switch in the shield saves. A choice that only repeats what
/// applies anyway is removed, so the list of sites stays short.
enum SiteChoice {
  struct Edit: Equatable {
    let exact: Bool
    let on: Bool?
  }

  static func edits(_ page: PageFilter, general: Bool, exact: Bool, on: Bool) -> [Edit] {
    if exact && page.host != nil {
      let without = page.siteOn ?? general
      return [Edit(exact: true, on: on == without ? nil : on)]
    }
    var edits = [Edit(exact: false, on: on == general ? nil : on)]
    // A choice for one host wins over its site, so it would hide this one.
    if page.host != nil, let host = page.hostOn, host != on {
      edits.append(Edit(exact: true, on: nil))
    }
    return edits
  }
}

/// The blocker for the pages of one window. Opening it reads files, so that
/// happens away from the main thread. Without rules no page may load.
@MainActor @Observable
final class PageFilters {
  struct Folders: Sendable {
    /// The app's own folder. The store makes `blocking` inside it.
    let data: URL
    /// Holds `lists` and `ublock`, with the licences.
    let shipped: URL
  }

  enum State { case starting, ready, unusable }
  var state = State.starting
  /// Changes when settings, lists or their downloads may look different.
  private(set) var changes = 0

  let session: Session
  @ObservationIgnored private let folders: Folders?
  @ObservationIgnored private var opening: Task<MobileFilters?, Never>?
  @ObservationIgnored private var connection: (metered: Bool, online: Bool)?
  @ObservationIgnored private(set) var closed = false
  /// Changes with every lock. Work that started before one keeps nothing.
  @ObservationIgnored private(set) var epoch = 0
  #if os(iOS)
    @ObservationIgnored var rules = WebRuleState()
  #endif

  init(session: Session, folders: Folders?) {
    self.session = session
    self.folders = folders
  }

  /// An isolated Space uses the list store of the ordinary window, which
  /// has always been opened first.
  func open() async -> MobileFilters? {
    guard !closed, let folders else { return nil }
    if let opening { return await opening.value }
    let session = self.session
    let task = Task.detached(priority: .userInitiated) {
      try? MobileFilters.open(
        session: session, data: folders.data.path, shipped: folders.shipped.path, ios: true)
    }
    opening = task
    let core = await task.value
    if core == nil {
      // The device can be locked just now. The next page asks again.
      opening = nil
      if !closed { state = .unusable }
    } else if let connection {
      core?.network(metered: connection.metered, online: connection.online)
    }
    return closed ? nil : core
  }

  /// Use the newest settings for new documents.
  func prepare(_ space: String) async -> Bool {
    guard let core = await open() else { return false }
    return await Task.detached(priority: .userInitiated) { core.prepare(space: space) }.value
  }

  /// A metered connection waits until a list is a week old.
  func network(metered: Bool, online: Bool) {
    connection = (metered, online)
    guard opening != nil else { return }
    Task { (await open())?.network(metered: metered, online: online) }
  }

  func updateNow() {
    Task {
      (await open())?.update(force: true)
      changed()
    }
  }

  func changed() { if !closed { changes &+= 1 } }

  func settings(_ space: String) -> FilterSettings? {
    _ = changes
    return try? session.filterSettings(space: space)
  }

  func page(_ space: String, url: String) -> PageFilter? {
    _ = changes
    return session.filterSite(space: space, url: url)
  }

  /// The session has locked and dropped its policies. Drop what WebKit
  /// compiled from this Space's own rules as well.
  func lock() {
    epoch += 1
    state = .starting
    #if os(iOS)
      rules = WebRuleState()
    #endif
  }

  func close() {
    closed = true
    opening = nil
    lock()
  }
}

extension Capabilities {
  /// One line for the shield. It names only what this engine leaves out.
  var limits: String {
    let missing = [
      (websockets, "block WebSocket connections"),
      (redirects, "replace blocked files"),
      (removeparam, "remove tracking from addresses"),
      (procedural && scriptlets, "run a list’s advanced page rules"),
      (csp, "apply a list’s security policies"),
      (counts, "count what it blocks"),
    ].filter { !$0.0 }.map(\.1)
    guard let last = missing.last else {
      return "WebKit supports every rule type that Mellow Next uses."
    }
    let first = missing.dropLast().joined(separator: ", ")
    return "WebKit can’t \(first.isEmpty ? last : "\(first) or \(last)")."
  }
}
