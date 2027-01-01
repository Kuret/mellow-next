import Foundation

#if canImport(FoundationNetworking)
  import FoundationNetworking
#endif

#if canImport(WebKit)
  import WebKit

  private enum WebKitSmokeFailure: Error {
    case refusedResourceTypes([String], Error?)
  }

  @MainActor
  private func checkWebKitResourceTypes() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: directory) }
    guard let store = WKContentRuleListStore(url: directory) else {
      throw CocoaError(.fileWriteUnknown)
    }
    // One unknown type makes WebKit reject the whole list.
    let types = ["fetch", "other", "ping", "websocket"]
    let rules = types.map { type in
      let trigger: [String: Any] = ["url-filter": "/test-\(type)", "resource-type": [type]]
      return ["trigger": trigger, "action": ["type": "block"]]
    }
    let json = String(decoding: try JSONSerialization.data(withJSONObject: rules), as: UTF8.self)
    try await withCheckedThrowingContinuation { (reply: CheckedContinuation<Void, Error>) in
      store.compileContentRuleList(forIdentifier: "resource-types", encodedContentRuleList: json) {
        list, error in
        if error != nil || list == nil {
          reply.resume(throwing: WebKitSmokeFailure.refusedResourceTypes(types, error))
        } else {
          reply.resume()
        }
      }
    }
  }
#endif

@main
struct BindingSmoke {
  // In the interop run, two independent JVM sessions have edited the same split.
  static func join(directory: String, profile: String) throws {
    let peer = try Session.open(directory: directory, profile: profile)
    func state(through sequence: UInt64) -> Sidebar {
      let deadline = ProcessInfo.processInfo.systemUptime + 12
      while ProcessInfo.processInfo.systemUptime < deadline {
        let sidebar = peer.sidebar()
        if sidebar.connected && sidebar.pending == 0 && sidebar.sequence == sequence {
          precondition(sidebar.conflicts == 0)
          return sidebar
        }
        Thread.sleep(forTimeInterval: 0.01)
      }
      fatalError("Timed out waiting for shared edit \(sequence).")
    }
    let merged = state(through: 10)
    peer.resumeSync()
    precondition(peer.syncDetails().contains("Server responded"))
    precondition(!peer.syncDetails().contains("upload"))
    precondition(merged.rows.count == 3 && merged.rows[0].folder)
    let first = merged.rows[1]
    let second = merged.rows[2]
    precondition(first.depth == 1 && first.title == "Café · Δ")
    precondition(first.requested == "Gecko" && second.requested == "WebKit")
    precondition(merged.globalEngine == "Chromium")
    let ids = try peer.paneIds(selected: first.id)
    precondition(ids == [first.id, second.id])
    peer.networkChanged()
    _ = try peer.perform(action: .swap, selected: first.id, value: "")
    let finished = state(through: 12)
    precondition(peer.syncDetails().contains("Last upload"))
    precondition(finished.rows.count == 2 && finished.rows[1].id == first.id)
    precondition(!finished.rows[1].split)
    print("Swift observed the offline edits, swapped the split and saw the remote close.")
  }

  static func meet(_ event: String) throws {
    try FileHandle.standardOutput.write(contentsOf: Data((event + "\n").utf8))
    guard readLine() == "continue" else { throw CocoaError(.fileReadCorruptFile) }
  }

  // The host-side handoff lab uses the Swift binding as its phone observer.
  static func servePeer(directory: String, profile: String) throws {
    let peer = try Session.open(directory: directory, profile: profile)
    func send(_ line: String) throws {
      try FileHandle.standardOutput.write(contentsOf: Data((line + "\n").utf8))
    }
    func waitFor(_ matches: (Sidebar) -> Bool) throws {
      let deadline = ProcessInfo.processInfo.systemUptime + 20
      repeat {
        let home = peer.sidebar()
        if !home.locked && home.conflicts == 0 && matches(home) { return }
        Thread.sleep(forTimeInterval: 0.02)
      } while ProcessInfo.processInfo.systemUptime < deadline
      throw CocoaError(.fileReadUnknown)
    }
    func live(_ home: Sidebar) -> Bool { home.connected && home.pending == 0 }
    try waitFor(live)
    try send("READY")
    while let line = readLine() {
      let words = line.split(separator: " ").map(String.init)
      switch (words.first ?? "", words.count) {
      case ("check", 4):
        try waitFor { home in
          guard live(home) else { return false }
          let space: Sidebar
          if words[1] == "home" {
            space = home
          } else {
            guard let target = home.spaces.first(where: { $0.name == words[1] }) else {
              return false
            }
            space = peer.workspace(space: target.id)
            guard space.spaceId == target.id else { return false }
          }
          guard !home.essentials.contains(where: { $0.url == words[3] }) else { return false }
          var copies = 0
          for info in home.spaces {
            let other = peer.workspace(space: info.id)
            guard other.spaceId == info.id, other.sequence == home.sequence else { return false }
            copies += other.rows.filter { $0.url == words[3] }.count
          }
          return copies == 1 && space.rows.contains {
            !$0.folder && !$0.recovered && $0.title == words[2] && $0.url == words[3]
          }
        }
      case ("open", 3):
        let tab = try peer.openUrl(space: "", url: words[1])
        let ticket = try peer.beginRename(space: false, target: tab.id)
        try ticket.save(title: words[2])
        try waitFor { home in
          live(home) && home.rows.contains {
            $0.id == tab.id && $0.title == words[2] && $0.url == words[1]
          }
        }
      case ("offline", 1):
        peer.setOnline(online: false)
        try waitFor { !$0.connected && $0.status == "Offline" }
      case ("rename", 3):
        let tabs = peer.sidebar().rows.filter { !$0.folder && $0.title == words[1] }
        guard tabs.count == 1 else { throw CocoaError(.fileReadCorruptFile) }
        let ticket = try peer.beginRename(space: false, target: tabs[0].id)
        try ticket.save(title: words[2])
        try waitFor { side in
          !side.connected && side.pending == 1
            && side.rows.contains { $0.id == tabs[0].id && $0.title == words[2] }
        }
      case ("online", 1):
        peer.setOnline(online: true)
        try waitFor(live)
      case ("gone", 2):
        try waitFor { home in
          live(home) && home.spaces.allSatisfy { space in
            let side = peer.workspace(space: space.id)
            return side.spaceId == space.id && side.sequence == home.sequence && live(side)
              && !(side.rows + side.essentials).contains { $0.url == words[1] }
          }
        }
      case ("done", 1):
        try send("OK")
        return
      default:
        throw CocoaError(.fileReadCorruptFile)
      }
      try send("OK")
    }
  }

  static func exerciseUndo(directory: String, profile: String) throws {
    let peer = try Session.open(directory: directory, profile: profile)
    func settled(_ step: String, connected: Bool = true, _ match: (Sidebar) -> Bool) -> Sidebar {
      let deadline = ProcessInfo.processInfo.systemUptime + 20
      repeat {
        let side = peer.sidebar()
        if side.connected == connected && side.pending == 0 && side.conflicts == 0 && match(side) {
          return side
        }
        Thread.sleep(forTimeInterval: 0.01)
      } while ProcessInfo.processInfo.systemUptime < deadline
      fatalError("Timed out during the group undo test (\(step)).")
    }

    let urls = ["pier", "cove", "jetty"].map { "https://ferry.test/\($0)" }
    func split(_ step: String) -> [Row] {
      let state = settled(step) { side in
        side.rows.map(\.url) == urls
          && peer.layout(tab: side.rows[0].id)?.dividers.first?.firstPercent == 63
      }
      let layout = peer.layout(tab: state.rows[0].id)!
      precondition(layout.dividers.count == 2 && layout.panes.count == 3)
      return state.rows
    }

    let original = split("initial split")
    peer.setOnline(online: false)
    _ = settled("offline", connected: false) { $0.status == "Offline" }
    try meet("offline")
    peer.setOnline(online: true)
    _ = settled("closed from Kotlin") { $0.rows.isEmpty }
    precondition(peer.savedTabs(space: "").map(\.url) == urls)
    let selected = try peer.reopen(space: "")
    let second = split("reopened in Swift")
    precondition(second.last?.id == selected.id)
    precondition(Set(original.map(\.id)).isDisjoint(with: second.map(\.id)))
    try meet("reopened")
    let picks = second.reversed().map(\.pick)
    let review = try peer.reviewClose(space: "", picks: picks)
    try peer.closeSelected(review: review)
    _ = settled("closed from Swift") { $0.rows.isEmpty }
    try meet("closed")
    let final = split("reopened in Kotlin")
    precondition(Set((original + second).map(\.id)).isDisjoint(with: final.map(\.id)))
    precondition(peer.savedTabs(space: "").isEmpty)
    try meet("restored-again")

    _ = settled("third close") { $0.rows.isEmpty }
    peer.setOnline(online: false)
    _ = settled("third close offline", connected: false) { $0.status == "Offline" }
    let offline = try peer.reopen(space: "")
    let live = LiveDocument(visit: offline, title: "Jetty")
    live.commit(session: peer, url: offline.url, share: true)
    live.userInput()
    precondition(peer.sidebar().pending > 0)
    try meet("offline-undo")
    peer.setOnline(online: true)
    let once = split("three simultaneous restores")
    precondition(live.change(session: peer) == .unchanged && !live.shouldFollow())
    precondition(once.last?.id == offline.id)
    precondition(once.last?.navigationId != offline.navigationId)
    precondition(Set(final.map(\.id)).isDisjoint(with: once.map(\.id)))
    precondition(peer.savedTabs(space: "").isEmpty)
    let agreed = peer.layout(tab: once[0].id)!
    try meet("agreed \(agreed.revision)")
  }

  // Each phone takes a turn after another device changed the split its menu
  // still shows. The second phone's menu also misses the first phone's swap.
  @MainActor
  static func exerciseHandoff(directory: String, profile: String, turn: Int) async throws {
    let peer = try Session.open(directory: directory, profile: profile)
    let browser = Browsing(session: peer)
    let orders = [
      ["pier", "jetty", "cove"], ["jetty", "pier", "cove"], ["jetty", "cove", "pier"],
      ["pier", "cove", "jetty"],
    ].map { $0.map { "https://ferry.test/\($0)" } }
    func shown(_ step: String, _ order: [String], divider: UInt8) -> Layout {
      let deadline = ProcessInfo.processInfo.systemUptime + 20
      repeat {
        browser.refresh()
        let side = browser.side
        if side.connected && side.pending == 0, let id = side.rows.first?.id,
          let layout = peer.layout(tab: id), layout.dividers.first?.firstPercent == divider,
          layout.panes.map({ side.item($0.tab)?.url }) == order
        {
          precondition(side.conflicts == 0 && side.rows.count == 3)
          return layout
        }
        Thread.sleep(forTimeInterval: 0.01)
      } while ProcessInfo.processInfo.systemUptime < deadline
      fatalError("Timed out during the split handoff test (\(step)).")
    }

    _ = shown("initial split", orders[0], divider: 50)
    let pier = browser.side.rows.first { $0.url == orders[0][0] }!.id
    browser.select(pier)
    await browser.drain()
    let stale = browser.layout!
    try meet("captured \(stale.revision)")

    let current = shown("other devices", orders[turn], divider: 63)
    precondition(current.gridId == stale.gridId && current.revision != stale.revision)
    let sequence = peer.sidebar().sequence
    browser.message = nil
    browser.swapPane(stale, tab: pier)
    await browser.drain()
    precondition(browser.message == "This tab or split changed. Try again.")
    precondition(peer.sidebar().pending == 0 && peer.sidebar().sequence == sequence)
    precondition(peer.layout(tab: pier)?.revision == current.revision)

    browser.refresh()
    let fresh = browser.layout!
    precondition(fresh.revision == current.revision)
    browser.message = nil
    browser.swapPane(fresh, tab: pier)
    await browser.drain()
    precondition(browser.message == nil)
    let swapped = shown("retry", orders[turn + 1], divider: 63)
    precondition(peer.sidebar().sequence == sequence + 1)
    precondition(swapped.gridId == stale.gridId)
    precondition(swapped.panes.map(\.id) == stale.panes.map(\.id))
    precondition(swapped.dividers.map(\.id) == stale.dividers.map(\.id))
    try meet("swapped \(swapped.revision)")
    let agreed = shown("agreement", orders[3], divider: 63)
    try meet("agreed \(agreed.revision)")
    browser.dispose()
  }

  // Drive the same visibility gates as the real sidebar. The Kotlin test
  // controls the draw callbacks here. UIKit rendering needs an Apple host.
  @MainActor
  static func exerciseTiming(directory: String, profile: String) throws {
    let peer = try Session.open(directory: directory, profile: profile)
    func waitFor(_ step: String, _ check: () -> Bool) {
      let deadline = ProcessInfo.processInfo.systemUptime + 15
      repeat {
        if check() { return }
        Thread.sleep(forTimeInterval: 0.01)
      } while ProcessInfo.processInfo.systemUptime < deadline
      fatalError("Timed out during the sidebar timing test (\(step)).")
    }

    waitFor("connection") { peer.sidebarCheck() != nil }
    let profile = AppleProfile { _, _ in throw CocoaError(.userCancelled) }
    profile.foreground = true
    profile.install(peer)
    let browser = profile.browser!
    browser.watchSidebar(true)
    waitFor("start") { peer.sidebarMark(revision: 0) != nil }
    precondition(browser.reveal)
    try meet("ready")
    waitFor("rename") {
      browser.refresh()
      return browser.side.rows.first?.title == "East quay"
    }
    let revision = browser.side.sequence
    let mark = peer.sidebarMark(revision: revision)!
    precondition(mark.ticket != nil)
    browser.reveal = false
    precondition(!browser.sidebarRefreshed(mark, visible: true))
    // The label can draw before a reveal or rotation finishes.
    browser.reveal = true
    precondition(!browser.sidebarRefreshed(mark, visible: false))
    browser.reveal = false
    browser.wide = true
    precondition(browser.docked && !browser.sidebarRefreshed(mark, visible: false))
    profile.resigning = true
    precondition(!browser.sidebarRefreshed(mark, visible: true))
    profile.resigning = false
    profile.foreground = false
    precondition(!browser.sidebarRefreshed(mark, visible: true))
    profile.foreground = true
    profile.busy = true
    precondition(!browser.sidebarRefreshed(mark, visible: true))
    profile.busy = false
    profile.error = "Test alert"
    precondition(!browser.sidebarRefreshed(mark, visible: true))
    profile.error = nil
    profile.tests = true
    precondition(!browser.sidebarRefreshed(mark, visible: true))
    profile.tests = false
    browser.sheet = .sync
    precondition(!browser.sidebarRefreshed(mark, visible: true))
    precondition(peer.sidebarMark(revision: revision)?.ticket != nil)
    try meet("covered")
    browser.sheet = nil
    // UIKit still presents the sheet during its closing animation.
    precondition(!browser.sidebarRefreshed(mark, visible: false))
    precondition(peer.sidebarMark(revision: revision)?.ticket != nil)
    precondition(browser.sidebarRefreshed(mark, visible: true))
    precondition(peer.sidebarMark(revision: revision)?.ticket == nil)
    try meet("drawn")
    _ = try peer.perform(action: .rename, selected: browser.side.rows[0].id, value: "Ferry")
    waitFor("both viewers") { peer.sidebarCheck()?.result.contains("2 of 2 replied") == true }
    precondition(peer.sidebarCheck()?.hasReadings == true)
    let report = peer.sidebarReport()!
    precondition(report.contains("\n3\t2\t") && report.contains("V1 ") && report.contains("V2 "))
    precondition(!report.contains("Ferry") && !report.contains("East quay"))
    browser.dispose()
    precondition(peer.sidebarCheck()?.active == false)
    precondition(peer.sidebarReport() == nil)
  }

  static func exerciseLockedHandoff(directory: String, profile: String, late: Bool) throws {
    let root = try Session.open(directory: directory, profile: profile)
    let name = "Ferry ledger"
    let publicAnchor = "https://quay.test/anchor"
    let publicTab = "https://quay.test/handoff"
    let protectedAnchor = "https://ferry-ledger.test/anchor"
    let protectedTab = "https://ferry-ledger.test/handoff"

    func waitFor(_ step: String, _ check: () -> Bool) {
      let deadline = ProcessInfo.processInfo.systemUptime + 20
      repeat {
        if check() { return }
        Thread.sleep(forTimeInterval: 0.01)
      } while ProcessInfo.processInfo.systemUptime < deadline
      fatalError("Timed out during the locked Space handoff (\(step)).")
    }

    waitFor("protected directory") { root.protectedSpaces().count == 1 }
    waitFor("ordinary history from Kotlin") {
      root.historyPage(query: "ANCHOR quay", before: "", limit: 2).entries.map(\.url) == [
        publicAnchor
      ]
    }
    let entry = root.protectedSpaces()[0]
    func unlock() throws -> Session {
      try root.openProtected(
        ticket: root.beginProtected(), space: entry.id, password: "the morning ferry goes east")
    }

    func read(_ peer: Session, _ urls: [String], titles: [String: String] = [:]) -> Sidebar {
      var side = peer.sidebar()
      waitFor(urls.joined(separator: ", ")) {
        side = peer.sidebar()
        return side.connected && side.pending == 0 && side.conflicts == 0 && !side.locked
          && side.rows.map(\.url) == urls
          && side.rows.allSatisfy { $0.title == (titles[$0.url] ?? $0.host) }
      }
      precondition(side.essentials.isEmpty)
      if peer.isIsolated() {
        precondition(peer.recent().isEmpty)
      } else {
        precondition(peer.historySuggestions(query: "ferry-ledger", limit: 1).isEmpty)
      }
      for row in side.rows {
        precondition(
          peer.currentVisit(tab: row.id)
            == Visit(id: row.id, navigationId: row.navigationId, url: row.url))
      }
      return side
    }

    func checkPublic(_ home: Sidebar, privateID: String? = nil) {
      precondition(root.protectedSpaces() == [entry] && entry.label == "Protected Space 1")
      precondition(home.spaceName != name)
      precondition(home.spaces.allSatisfy { $0.id != entry.id && $0.name != name })
      precondition(root.findTabs(space: "", query: "ferry-ledger.test", limit: 10).isEmpty)
      precondition(root.findTabs(space: "", query: name, limit: 10).isEmpty)
      if let privateID { precondition(root.currentVisit(tab: privateID) == nil) }
    }

    // The creator is already unlocked. A newly linked device only gets the
    // numbered entry until someone opens this Space on that device.
    if late {
      checkPublic(read(root, [publicAnchor]))
      do {
        _ = try root.openProtected(
          ticket: root.beginProtected(), space: entry.id, password: "a different test password")
        preconditionFailure()
      } catch LabError.SpacePassword {
        checkPublic(read(root, [publicAnchor]))
      }
    }

    // The old handle stays alive throughout the handoff and is released before reopening.
    func handoff() throws -> Row {
      let secret = try unlock()
      let anchor = read(secret, [protectedAnchor]).rows[0]
      if late { try root.lockProtectedSpaces() }

      func stage(
        _ step: String, _ publicURLs: [String], _ privateURLs: [String],
        titles: [String: String] = [:]
      ) throws {
        let home = read(root, publicURLs, titles: titles)
        checkPublic(home, privateID: anchor.id)
        if late {
          let hidden = secret.sidebar()
          precondition(hidden.locked && hidden.rows.isEmpty && hidden.essentials.isEmpty)
          precondition(hidden.spaces.isEmpty && hidden.spaceName.isEmpty)
          precondition(!secret.protectedActive() && !secret.protectedInput())
          precondition(secret.currentVisit(tab: anchor.id) == nil)
          try meet("\(step) \(home.sequence)")
        } else {
          let side = read(secret, privateURLs, titles: titles)
          precondition(side.spaceName == name)
          precondition(side.rows.first { $0.url == protectedAnchor }?.id == anchor.id)
          try meet("\(step) \(home.sequence) \(side.sequence)")
        }
      }

      try stage("ready", [publicAnchor], [protectedAnchor])
      try stage("opened", [publicAnchor, publicTab], [protectedAnchor, protectedTab])
      try stage("moved", [publicTab, publicAnchor], [protectedTab, protectedAnchor])
      let rootTab = root.sidebar().rows.first { $0.url == publicTab }!.id
      let secretTab = late ? nil : secret.sidebar().rows.first { $0.url == protectedTab }!.id
      if let secretTab {
        _ = try root.perform(action: .rename, selected: rootTab, value: "Quay map")
        _ = try secret.perform(action: .rename, selected: secretTab, value: "Ferry manifest")
        _ = try secret.perform(action: .rename, selected: anchor.id, value: "Night crossing")
      }

      if !late {
        let row = root.sidebar().rows.first { $0.id == rootTab }!
        for _ in 0..<2 { try root.rememberVisit(tab: row.id, expected: row.navigationId) }
      }
      waitFor("two ordinary visits while the protected Space is locked") {
        let visits = root.historyPage(query: "map handoff", before: "", limit: 3).entries
        return visits.map(\.url) == [publicTab, publicTab] && visits[0].id != visits[1].id
          && visits.allSatisfy { $0.visitedMs > 0 }
      }
      precondition(root.historySuggestions(query: "map", limit: 5).map(\.url) == [publicTab])
      try stage(
        "renamed", [publicTab, publicAnchor], [protectedTab, protectedAnchor],
        titles: [
          publicTab: "Quay map", protectedTab: "Ferry manifest", protectedAnchor: "Night crossing",
        ])
      try stage(
        "closed", [publicAnchor], [protectedAnchor], titles: [protectedAnchor: "Night crossing"])
      precondition(root.currentVisit(tab: rootTab) == nil)
      waitFor("ordinary history clear") {
        root.historyPage(query: "", before: "", limit: 5).entries.isEmpty
      }
      if let secretTab { precondition(secret.currentVisit(tab: secretTab) == nil) }
      return anchor
    }

    let anchor = try handoff()
    if late {
      let reopened = try unlock()
      let side = read(reopened, [protectedAnchor], titles: [protectedAnchor: "Night crossing"])
      precondition(side.spaceName == name && side.rows[0].id == anchor.id)
      precondition(side.rows[0].navigationId == anchor.navigationId)
      precondition(reopened.findTabs(space: "", query: protectedTab, limit: 10).isEmpty)
      checkPublic(read(root, [publicAnchor]), privateID: anchor.id)
      try meet("reopened \(side.sequence)")
    }
  }

  // Three Kotlin peers and two Swift peers share one disposable relay.
  // Wait on state, not delays, and put no URLs or credentials on the pipe.
  @MainActor
  static func exerciseSpaces(directory: String, profile: String, offline: Bool) async throws {
    let owner = try Session.open(directory: directory, profile: profile)
    func waitFor(_ step: String, _ check: () -> Bool) {
      let deadline = ProcessInfo.processInfo.systemUptime + 20
      repeat {
        if check() { return }
        Thread.sleep(forTimeInterval: 0.01)
      } while ProcessInfo.processInfo.systemUptime < deadline
      fatalError("Timed out during the Space sync test (\(step)).")
    }
    func synced(_ session: Session, _ path: String) -> Bool {
      let state = session.sidebar()
      return state.connected && state.pending == 0 && state.conflicts == 0
        && state.rows.contains { $0.url == "https://\(path)" }
    }
    waitFor("directory") {
      owner.protectedSpaces().count == 1 && owner.isolatedSpaces().count == 1
        && synced(owner, "shared.test/one")
    }
    let entry = owner.protectedSpaces()[0]
    precondition(entry.label == "Protected Space 1")
    let isolated = try owner.openIsolated(space: owner.isolatedSpaces()[0].id)
    func unlock() throws -> Session {
      try owner.openProtected(
        ticket: owner.beginProtected(), space: entry.id, password: "the morning ferry goes east")
    }
    // Returning releases the old Swift handle before a fresh unlock.
    func lockFirstTab() throws {
      let secret = try unlock()
      waitFor("initial tabs") {
        synced(isolated, "cabin.test/one") && synced(secret, "ferry.test/one")
      }
      if offline {
        owner.setOnline(online: false)
        waitFor("offline") {
          !owner.sidebar().connected && !secret.sidebar().connected && !isolated.sidebar().connected
        }
        let tab = secret.sidebar().rows[0]
        _ = try secret.perform(action: .rename, selected: tab.id, value: "Ferry at dawn")
        precondition(secret.sidebar().pending == 1)
        let cabin = isolated.sidebar().rows[0]
        _ = try isolated.perform(action: .rename, selected: cabin.id, value: "Forest lodge")
        precondition(isolated.sidebar().pending == 1)
      }
      try owner.lockProtectedSpaces()
      precondition(secret.sidebar().locked && secret.sidebar().rows.isEmpty)
      precondition(!secret.protectedActive() && !isolated.sidebar().locked)
    }
    try lockFirstTab()
    try meet("locked")
    owner.networkChanged()
    owner.resumeSync()
    if offline {
      precondition(owner.sidebar().status == "Offline")
      owner.setOnline(online: true)
    }
    waitFor("other Spaces while locked") {
      let state = isolated.sidebar()
      return synced(owner, "shared.test/two") && state.connected && state.pending == 0
        && state.conflicts == (offline ? 1 : 0)
        && state.rows.first?.url == "https://cabin.test/two"
    }
    if offline {
      precondition(owner.editReviews(space: "").isEmpty)
      let reviews = isolated.editReviews(space: "")
      precondition(reviews.count == 1)
      let review = reviews[0]
      precondition(review.current == "Cliff cabin" && review.mine == "Forest lodge")
      let browser = Browsing(session: isolated)
      browser.resolveEdit(review, useMine: false)
      await browser.drain()
      precondition(isolated.editReviews(space: "") == reviews)
      browser.sheet = .history
      browser.resolveEdit(review, useMine: true)
      await browser.drain()
      precondition(browser.sheet == nil && browser.message != nil)
      precondition(isolated.editReviews(space: "").isEmpty)
      browser.dispose()
    }
    waitFor("chosen name") {
      let state = isolated.sidebar()
      return state.connected && state.pending == 0 && state.rows.first?.title == "Forest lodge"
    }
    precondition(owner.findTabs(space: "", query: "ferry", limit: 10).isEmpty)
    precondition(isolated.findTabs(space: "", query: "ferry", limit: 10).isEmpty)
    let secret = try unlock()
    waitFor("offline rename and remote navigation") {
      synced(secret, "ferry.test/two") && secret.sidebar().rows.first?.title == "Ferry at dawn"
    }
    precondition(secret.recent().isEmpty)
    if !offline {
      _ = try secret.openUrl(space: "", url: "https://ferry.test/return")
    }
    waitFor("Swift open") { synced(secret, "ferry.test/return") }
    try meet("open")
    waitFor("Kotlin close") {
      synced(secret, "ferry.test/two") && secret.sidebar().rows.count == 1
    }
    try secret.lock()
    try isolated.lock()
    precondition(secret.sidebar().rows.isEmpty && isolated.sidebar().rows.isEmpty)
    precondition(owner.sidebar().rows.count == 2)
  }

  #if MELLOW_SITE_CHECK
    @MainActor
    private static func checkSiteRestart(_ directory: URL, reopen: Bool) async throws {
      let path = directory.appendingPathComponent("expected.plist")
      let store = SiteCheckStore(parent: directory)
      let phase = try store.phase()
      precondition(phase == (reopen ? .ready : .start))
      var ids: [UUID] = []
      var erased: [UUID] = []
      var steps = 0
      var ports = Set<Int>()
      try await store.run(reopen ? .verify : .save, erase: { erased.append($0) }) { sample in
        do {
          _ = try SiteCheckStore(parent: directory).phase()
          preconditionFailure("A second test window accessed a running check")
        } catch SiteCheckError.busy {}
        if !ids.contains(sample.browser.dataStore!) { ids.append(sample.browser.dataStore!) }
        let slot = [0, 0, 1, 2, 3][steps]
        precondition(sample.number == steps + 1)
        precondition(sample.restored == (reopen || steps == 1))
        precondition(sample.sessionAtOpen == (steps == 1))
        precondition(sample.browser.dataStore == ids[slot])
        let url = URL(string: sample.probe.url)!
        ports.insert(url.port!)
        precondition(url.host == "127.0.0.1" && url.lastPathComponent == "saved-\(slot)")
        var value = sample.origin.evidence(id: sample.probe.id)!
        for n: UInt32 in [1, 2] {
          value.ready = n
          value.stored = n
          value.fresh = sample.restored ? 0 : 1
          value.restored = n - value.fresh
          value.reusedTab = n - 1
          value.reusedSession = steps == 1 ? n : n - 1
          precondition(sample.accepts(value, requests: n))
          value.reusedSession = steps == 1 ? n - 1 : n
          precondition(!sample.accepts(value, requests: n))
          value.reusedSession = steps == 1 ? n : n - 1
          value.reusedTab = n
          precondition(!sample.accepts(value, requests: n))
          value.reusedTab = n - 1
          value.stored = 0
          precondition(!sample.accepts(value, requests: n))
        }
        steps += 1
      }
      precondition(steps == 5 && ids.count == 4 && ports.count == 1)
      let observed = [String(ports.first!)] + ids.map(\.uuidString)
      let after = try store.phase()
      if reopen {
        let expected = try PropertyListDecoder().decode([String].self, from: Data(contentsOf: path))
        precondition(expected == observed && after == .start && erased == ids)
        print("Swift reopened five Spaces on the same origin with the four expected data stores.")
        try await checkInterruptedSiteTest(directory)
      } else {
        try PropertyListEncoder().encode(observed).write(to: path, options: .atomic)
        precondition(after == .closeApp && erased.isEmpty)
        try await checkSimulatorStore(directory, manual: ids)
        let fresh = SiteCheckStore(parent: directory)
        let old = SiteCheckStore(
          parent: directory, process: UUID(), now: { Date().addingTimeInterval(1801) })
        let ahead = SiteCheckStore(
          parent: directory, process: UUID(), now: { Date().addingTimeInterval(-60) })
        for (check, expected) in [
          (fresh, SiteCheckPhase.closeApp), (old, .expired), (ahead, .expired),
        ] {
          let current = try check.phase()
          precondition(current == expected)
          do {
            try await check.run(.verify, erase: { _ in preconditionFailure() }) { _ in
              preconditionFailure()
            }
            preconditionFailure("An invalid launch was accepted")
          } catch SiteCheckError.restart {}
        }
      }
    }

    @MainActor
    private static func checkSimulatorStore(_ directory: URL, manual: [UUID]) async throws {
      let run = SiteCheckStore(parent: directory, simulatorRun: .start)
      let restart = SiteCheckStore(parent: directory, simulatorRun: .reopen, process: UUID())
      let before = try await run.prepare { _ in preconditionFailure() }
      precondition(before == .start)
      do {
        _ = try await restart.prepare { _ in preconditionFailure() }
        preconditionFailure("An automatic check used a manual receipt")
      } catch SiteCheckError.restart {}
      var automatic = Set<UUID>()
      try await run.run(.save, erase: { _ in preconditionFailure() }) {
        automatic.insert($0.browser.dataStore!)
      }
      precondition(automatic.count == 4 && automatic.isDisjoint(with: manual))
      let ready = try await restart.prepare { _ in preconditionFailure() }
      precondition(ready == .ready)
      // Simulate quitting Xcode before the second launch. A new test must
      // collect its own stores and leave the manual check ready to verify.
      let reset = try await run.prepare { precondition(automatic.remove($0) != nil) }
      precondition(reset == .start && automatic.isEmpty)
      let untouched = try await SiteCheckStore(parent: directory, process: UUID()).prepare {
        _ in preconditionFailure()
      }
      precondition(untouched == .ready)
    }

    @MainActor
    private static func checkInterruptedSiteTest(_ directory: URL) async throws {
      let store = SiteCheckStore(parent: directory)
      let other = SiteCheckStore(parent: directory, process: UUID())
      var interrupted: UUID?
      do {
        try await store.run(.save, erase: { _ in throw SiteCheckError.cleanup }) { sample in
          interrupted = sample.browser.dataStore
          throw SiteCheckError.page
        }
        preconditionFailure("An interrupted write left a valid ticket")
      } catch SiteCheckError.cleanup {}
      let stale = try other.phase()
      precondition(stale == .interrupted && interrupted != nil)
      var cleaned: [UUID] = []
      try await other.run(.discard, erase: { cleaned.append($0) }) { _ in preconditionFailure() }
      let cleared = try other.phase()
      precondition(cleared == .start && cleaned == [interrupted!])
      // A load failure after reopening must invalidate all replay evidence,
      // including when the platform refuses to delete one store.
      var ids = Set<UUID>()
      try await store.run(.save, erase: { _ in preconditionFailure() }) { sample in
        ids.insert(sample.browser.dataStore!)
      }
      var failed: UUID?
      do {
        try await other.run(
          .verify,
          erase: { id in
            precondition(ids.remove(id) != nil)
            if failed == nil {
              failed = id
              throw SiteCheckError.cleanup
            }
          }
        ) { _ in throw SiteCheckError.mismatch("ready=0") }
        preconditionFailure("A failed read passed verification")
      } catch SiteCheckError.cleanup {}
      let retry = try other.phase()
      precondition(retry == .interrupted && ids.isEmpty && failed != nil)
      try await other.run(.discard, erase: { precondition($0 == failed) }) { _ in
        preconditionFailure()
      }
      let final = try other.phase()
      precondition(final == .start)
    }
  #endif

  static func main() async throws {
    let label = buildLabel()
    precondition(label.contains(" · ") && label.utf8.count < 64)
    #if MELLOW_SITE_CHECK
      if CommandLine.arguments.count == 3
        && ["--save-sites", "--reopen-sites"].contains(CommandLine.arguments[1])
      {
        try await checkSiteRestart(
          URL(fileURLWithPath: CommandLine.arguments[2]),
          reopen: CommandLine.arguments[1] == "--reopen-sites")
        return
      }
    #endif
    if CommandLine.arguments.count == 4 && CommandLine.arguments[1] == "--peer" {
      do {
        try servePeer(directory: CommandLine.arguments[2], profile: CommandLine.arguments[3])
      } catch {
        exit(1)
      }
      return
    }
    if CommandLine.arguments.count == 4 && CommandLine.arguments[1] == "--reconnect-split" {
      try await exerciseReconnectSplit(
        directory: CommandLine.arguments[2], profile: CommandLine.arguments[3])
      return
    }
    if CommandLine.arguments.count == 4 && CommandLine.arguments[1] == "--undo" {
      try exerciseUndo(directory: CommandLine.arguments[2], profile: CommandLine.arguments[3])
      return
    }
    if CommandLine.arguments.count == 4 && CommandLine.arguments[1] == "--timing" {
      try exerciseTiming(directory: CommandLine.arguments[2], profile: CommandLine.arguments[3])
      return
    }
    if CommandLine.arguments.count == 5 && CommandLine.arguments[1] == "--handoff" {
      try await exerciseHandoff(
        directory: CommandLine.arguments[2], profile: CommandLine.arguments[3],
        turn: Int(CommandLine.arguments[4])!)
      return
    }
    if CommandLine.arguments.count == 5 && CommandLine.arguments[1] == "--spaces" {
      let role = CommandLine.arguments[4]
      if role == "handoff-editor" || role == "handoff-late" {
        try exerciseLockedHandoff(
          directory: CommandLine.arguments[2], profile: CommandLine.arguments[3],
          late: role == "handoff-late")
        return
      }
      try await exerciseSpaces(
        directory: CommandLine.arguments[2], profile: CommandLine.arguments[3],
        offline: role == "offline")
      return
    }
    if CommandLine.arguments.count == 3 && CommandLine.arguments[1] == "--link" {
      try await exercisePersonalLink(directory: CommandLine.arguments[2])
      return
    }
    if CommandLine.arguments.count == 3 {
      try join(directory: CommandLine.arguments[1], profile: CommandLine.arguments[2])
      return
    }
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let session = try Session.open(directory: directory.path, profile: nil)
    precondition(session.syncDetails().isEmpty)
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
    let current = paired.sidebar().rows
    precondition(current.first?.paneIndex == 1)
    let panes = current.map { LoadedPane(row: $0) }
    let ordered = panes.reconcile(current) { _ in false }
    precondition(ordered.map(\.id) == [second, first])
    _ = try paired.perform(action: .navigate, selected: first, value: "")
    _ = try paired.perform(action: .close, selected: second, value: "")
    let copies = ordered.reconcile(paired.sidebar().rows) { $0 == first }
    precondition(copies.count == 1 && copies[0].localCopy && copies[0].id == first)
    precondition(!copies.isSharedSplit && copies.reconcile([]) { _ in false } == copies)
    precondition(ordered.reconcile(paired.sidebar().rows) { _ in false }.isEmpty)
    precondition(session.sidebar().rows.isEmpty)
    let studio = try session.createSpace(title: "Studio")
    let target = address(input: "docs.example.test", provider: "DuckDuckGo")!
    let guide = try session.openUrl(space: studio, url: target.url)
    let doc = try session.navigate(
      tab: guide.id, expected: guide.navigationId, url: target.url + "guide")
    _ = try session.describe(tab: guide.id, expected: doc.navigationId, title: "Guide")
    try session.rememberVisit(tab: guide.id, expected: doc.navigationId)
    precondition(session.recent().first?.title == "Guide")
    try session.closeTab(tab: guide.id)
    let restored = try session.reopen(space: studio)
    precondition(restored.id != guide.id && restored.url == doc.url)
    let copy = try session.compareTab(
      tab: restored.id, expected: restored.navigationId, engine: "Gecko", stacked: false)
    let pair = try session.paneIds(selected: copy.id)
    precondition(pair == [restored.id, copy.id])
    precondition(session.workspace(space: studio).rows.last?.requested == "Gecko")
    precondition(copy.url == restored.url && copy.id != restored.id)
    try session.relocate(item: restored.id, placement: .essentials, anchor: "")
    precondition(session.layout(tab: copy.id) == nil)
    precondition(session.workspace(space: studio).essentials.first?.id == restored.id)
    let snapshot = Data(
      #"{"spaces":[{"uuid":"w","name":"Zen"}],"tabs":[{"zenSyncId":"a","zenWorkspace":"w","entries":[{"url":"https://lake.test/"}]}]}"#
        .utf8)
    let review = try session.reviewZen(bytes: snapshot)
    precondition(review.canImport && review.tabs == 1)
    let books = try session.confirmZen(ticket: review.ticket, useCurrent: [])
    let before = try session.beforeImport(space: studio)
    precondition(before?.spaces.count == 2 && before?.essentials.first?.id == restored.id)
    precondition(session.workspace(space: books).rows.first?.url == "https://lake.test/")
    let repeatReview = try session.reviewZen(bytes: snapshot)
    precondition(!repeatReview.canImport && repeatReview.existing == 2)
    try session.forgetBeforeImport()
    print("Swift session checks passed")
    #if canImport(WebKit)
      try await checkWebKitResourceTypes()
    #endif
    try await exerciseBrowser()
    #if MELLOW_SITE_CHECK
      try await checkBrowserFixtures()
      checkSiteReports()
      try await checkSiteVisits()
    #endif
  }
}

#if MELLOW_SITE_CHECK
  @MainActor
  private func checkSiteReports() {
    let report = SiteCheckReport(
      action: .regular, visit: 20, icons: 12, failure: nil, form: .success(.passed),
      filters: .success(FilterReport(scripts: .blocked, worker: .unavailable, cosmetic: false))
    ).text(tablet: true, webKit: "WebKit build 8618.2.3")
    for item in [
      "iPadOS", buildLabel(), "WebKit build 8618.2.3", "Test icons · 12", "Form privacy · Passed",
      "Page requests · Blocked", "Service worker requests · Unavailable",
    ] {
      precondition(report.contains(item))
    }

    let error = NSError(domain: "https://test.invalid/profile", code: 5)
    let failed = SiteCheckReport(
      action: .regular, visit: 2, icons: 1, failure: error, form: .success(.sharedResult),
      filters: .failure(error), missingIcons: [2]
    ).text(tablet: false, webKit: "WebKit")
    precondition(failed.contains("Missing test icons on visits · 2"))
    precondition(!report.contains("Missing test icons"))
    precondition(failed.contains("iOS") && failed.contains("Visits · 2 of 20"))
    precondition(failed.contains("receipt") && failed.contains("Blocking"))
    precondition(!failed.contains("test.invalid") && !failed.contains("passed"))

    let forward = SiteCheckReport(
      action: .regular, visit: 20, icons: 20, failure: nil,
      form: .failure(SiteCheckError.forward), filters: nil
    ).text(tablet: false, webKit: "WebKit")
    precondition(forward.contains("Form privacy · Couldn’t confirm that Forward shared the separate visit."))
    precondition(!forward.contains("Form privacy · Passed") && !forward.contains("127.0.0.1"))
    let waiting = SiteCheckReport(
      action: .regular, visit: 20, icons: 20, failure: nil,
      form: .success(.forwardUnconfirmed), filters: nil
    ).text(tablet: false, webKit: "WebKit")
    precondition(waiting.contains("Form privacy · Incomplete") && !waiting.contains("Forward"))

    let restart = SiteCheckReport(
      action: .verify, visit: 5, icons: 5, failure: nil, form: nil, filters: nil
    ).text(tablet: true, webKit: "WebKit")
    precondition(restart.contains("restart check") && !restart.contains("Form privacy"))
    precondition(!restart.contains("Blocking"))
  }

  @MainActor
  private func exerciseForm(_ visit: SiteVisit) async throws {
    let result = try await visit.checkForm { page, id, initial in
      let client = URLSession(configuration: .ephemeral)
      defer { client.invalidateAndCancel() }
      let entry = URL(string: initial.url)!
      precondition(entry.host == "127.0.0.1" && entry.lastPathComponent == "entry")
      let browser = visit.browser
      @MainActor func sample() async -> FormStatus {
        await browser.drain()
        return visit.origin.formProgress(
          id: id, initial: initial, visible: page.url, shareable: page.shareable)
      }
      @MainActor func load(_ step: String, _ expected: String, share: Bool) async throws {
        let url = entry.deletingLastPathComponent().appendingPathComponent(step)
        var request = URLRequest(url: url)
        if step == "send" {
          request.httpMethod = "POST"
          request.httpBody = Data()
        }
        let (_, response) = try await client.data(for: request)
        guard (response as? HTTPURLResponse)?.statusCode == 200,
          let landed = response.url, landed.lastPathComponent == expected
        else { throw SiteCheckError.page }
        browser.commit(page, url: landed.absoluteString, share: share)
        browser.finished(page, title: nil, success: true)
      }
      try await load("entry", "entry", share: true)
      let posted = await sample()
      precondition(posted == .submitting)
      try await load("send", "receipt", share: false)
      let receipt = await sample()
      precondition(receipt == .reviewing)
      try await load("receipt", "receipt", share: false)
      let refreshed = await sample()
      precondition(refreshed == .reviewing)
      precondition(visit.origin.currentVisit(tab: page.tab) == initial)
      let next = entry.deletingLastPathComponent().appendingPathComponent("review")
      browser.inPage(page, url: next.absoluteString, title: nil)
      let reviewed = await sample()
      precondition(reviewed == .following)
      @MainActor func travel(_ step: String, share: Bool) async throws {
        try await load(step, step, share: share)
        let stage = await sample()
        precondition(stage == .history)
      }
      try await load("link", "done", share: true)
      let destination = await sample()
      precondition(destination == .history)
      try await travel("review", share: true)
      try await travel("done", share: true)
      let link = visit.origin.currentVisit(tab: page.tab)
      try await travel("review", share: false)
      let edit = entry.deletingLastPathComponent().appendingPathComponent("restored")
      browser.inPage(page, url: edit.absoluteString, title: nil)
      let restored = await sample()
      precondition(restored == .history && visit.origin.currentVisit(tab: page.tab) == link)
      try await travel("done", share: true)
      // The visit can commit before WebKit offers it for sharing.
      let forward = visit.origin.currentVisit(tab: page.tab)
      try await load("review", "review", share: false)
      let unconfirmed = await sample()
      precondition(unconfirmed == .forwardUnconfirmed)
      precondition(visit.origin.currentVisit(tab: page.tab) == forward)
      try await load("review", "review", share: true)
      let result = await sample()
      precondition(visit.origin.currentVisit(tab: page.tab)?.url == next.absoluteString)
      return result
    }
    precondition(result == .passed && visit.browser.active === visit.page && !visit.page.closed)
  }

  @MainActor
  private func checkBrowserFixtures() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let browser = Browsing(session: try BrowserCheck.open(directory))
    defer { browser.dispose() }
    let rows = browser.side.rows
    precondition(!browser.side.paired && browser.active == nil && browser.row == nil)
    precondition(rows.map(\.title) == ["Fixture one", "Fixture two"])
    precondition(rows[0].url != rows[1].url)
    let client = URLSession(configuration: .ephemeral)
    defer { client.invalidateAndCancel() }
    for (row, marker) in zip(rows, ["<h1>Engine check</h1>", ">Tap</button>"]) {
      let target = URL(string: row.url)!
      precondition(target.host == "127.0.0.1")
      let (body, response) = try await client.data(from: target)
      precondition((response as? HTTPURLResponse)?.statusCode == 200)
      precondition(String(decoding: body, as: UTF8.self).contains(marker))
    }
    browser.select(rows[0].id)
    precondition(browser.row?.id == rows[0].id && browser.splitSource(rows[0]) != nil)
  }

  @MainActor
  private func checkSiteVisits() async throws {
    var removed = Set<UUID>()
    var observed = Set<UUID>()
    var pages = Set<String>()
    var markers: [String] = []
    weak var brief: Browsing?
    var temporaryVisits = 0
    var retiring: [Task<Void, Error>] = []
    let check = SiteCheckStore(
      parent: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString))
    try await check.run(.regular) { id in
      precondition(removed.insert(id).inserted && observed.contains(id))
    } load: { visit in
      precondition(pages.insert(visit.probe.id).inserted && visit.number == pages.count)
      if [6, 11, 16].contains(visit.number) {
        // SwiftUI can retain the old WebSurface across the lock until the next render.
        retiring.append(
          Task { @MainActor [window = visit.browser] in
            let deadline = ContinuousClock.now.advanced(by: .seconds(5))
            while !window.session.sidebar().locked && ContinuousClock.now < deadline {
              try await Task.sleep(for: .milliseconds(5))
            }
            try await Task.sleep(for: .milliseconds(80))
            precondition(window.session.sidebar().locked)
          }
        )
      }
      if let store = visit.browser.dataStore {
        precondition(observed.insert(store).inserted != visit.restored)
        precondition(!removed.contains(store))
      } else {
        // No identifier names this store. Only the same unlocked window
        // may find earlier data. Reading it via WebKit needs a device.
        precondition(visit.browser.protectedSpace && visit.browser.separate)
        precondition((brief === visit.browser) == visit.restored)
        brief = visit.browser
        temporaryVisits += 1
      }
      if visit.number == 1 {
        let expected = FilterReport(scripts: .blocked, worker: .unavailable, cosmetic: false)
        let report = try await visit.checkFilters { page, id in
          precondition(visit.browser.active === page && page.url.hasSuffix("/filter"))
          precondition(visit.origin.filterReport(id: id)?.scripts == .waiting)
          return expected
        }
        precondition(report == expected && visit.browser.active === visit.page)
        try await exerciseForm(visit)
        do {
          _ = try await visit.checkFilters { _, _ in throw SiteCheckError.timeout }
          preconditionFailure("An interrupted filter check must report its failure")
        } catch SiteCheckError.timeout {}
        precondition(visit.browser.active === visit.page && !visit.page.closed)
      }
      markers.append(visit.probe.url.components(separatedBy: "/").last!)
      // Feed the test app's marker to the real write queue and icon store.
      // Reading the asset via WebKit itself is covered only on a device.
      precondition(!visit.receivedIcon)
      let browser = visit.browser
      browser.commit(visit.page, url: visit.probe.url, share: true)
      browser.finished(visit.page, title: "Test", success: true)
      let request = browser.icons.request(for: visit.page, in: browser)!
      var pixels = Data(repeating: 0, count: 24 * 24 * 4)
      browser.icons.receive(pixels.base64EncodedString(), request: request, in: browser)
      await browser.drain()
      precondition(!visit.receivedIcon)
      browser.commit(visit.page, url: visit.probe.url, share: true)
      browser.finished(visit.page, title: "Test", success: true)
      let reload = browser.icons.request(for: visit.page, in: browser)!
      for index in stride(from: 3, to: pixels.count, by: 4) { pixels[index] = 255 }
      browser.icons.receive(pixels.base64EncodedString(), request: reload, in: browser)
      await browser.drain()
      precondition(visit.receivedIcon)
      var evidence = visit.origin.evidence(id: visit.probe.id)!
      for n: UInt32 in [1, 2] {
        evidence.ready = n
        evidence.stored = n
        evidence.fresh = visit.restored ? 0 : 1
        evidence.restored = n - evidence.fresh
        evidence.reusedTab = n - 1
        precondition(visit.accepts(evidence, requests: n))
        evidence.leaks = 1
        precondition(!visit.accepts(evidence, requests: n))
        let failed = SiteCheckReport(
          action: .regular, visit: visit.number, icons: 0,
          failure: visit.mismatch(evidence, requests: n), form: nil, filters: nil
        ).text(tablet: false, webKit: "WebKit")
        precondition(failed.contains("visit=\(visit.number) request=\(n)"))
        precondition(failed.contains("leaks=1 read=unreported"))
        precondition(!failed.contains(visit.probe.url) && !failed.contains(visit.probe.id))
        evidence.leaks = 0
        let timedOut = SiteCheckReport(
          action: .regular, visit: visit.number, icons: 0,
          failure: visit.timedOut(evidence, requests: n), form: nil, filters: nil
        ).text(tablet: false, webKit: "WebKit")
        precondition(timedOut.contains("45 seconds.\nvisit=\(visit.number) request=\(n)"))
        precondition(timedOut.contains("driver=false committed=true loading=false"))
        precondition(timedOut.contains("engineSeen=false controls=0 redirectStarts=0 redirectHits=0"))
        precondition(!timedOut.contains(visit.probe.url) && !timedOut.contains(visit.probe.id))
        evidence.reusedTab = 1 - evidence.reusedTab
        precondition(!visit.accepts(evidence, requests: n))
      }
    }
    for window in retiring { try await window.value }
    precondition(removed == observed && removed.count == 7)
    precondition(
      markers == [0, 0, 1, 1, 2, 1, 1, 1, 2, 3, 3, 3, 3, 4, 4, 4, 4, 0, 0, 2].map { "store-\($0)" })
    precondition(temporaryVisits == 4 && brief == nil)
    print(
      "Swift selected the expected stores across 20 visits and retired all seven test profiles.")
  }
#endif
