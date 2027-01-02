import Foundation

// Exercise the exact app-facing callback boundary on non-Apple test hosts.
// The real app requests the built-in system store.
private final class TestDeviceStorage: DeviceStorage, @unchecked Sendable {
  private let lock = NSLock()
  private var keys: [String: Data] = [:]
  func protect(slot: String, key: Data) -> Data? {
    lock.withLock {
      guard keys[slot] == nil else { return nil }
      keys[slot] = key
      return Data()
    }
  }
  func recover(slot: String, wrapped: Data) -> Data? {
    lock.withLock { wrapped.isEmpty ? keys[slot] : nil }
  }
}

private func exerciseRuleSets() {
  let digest = { (c: String) in String(repeating: c, count: 64) }
  let old = RuleSets.names([digest("a"), digest("b")])
  let new = RuleSets.names([digest("a"), digest("c"), digest("d")])
  precondition(Set(old).isDisjoint(with: new) && new == RuleSets.names([digest("a"), digest("c"), digest("d")]))
  var known = [new[2], old[1], new[0], old[0], "another-app", "mellow-" + digest("e")]
  precondition(RuleSets.complete(known) == [old])
  known.append(new[1])
  precondition(RuleSets.complete(known).contains(new))
  let surplus = RuleSets.surplus(known, keeping: new)
  precondition(surplus.count == 3 && !surplus.contains("another-app"))
  precondition(RuleSets.complete([]).isEmpty && RuleSets.complete(["mellow---", "mellow-1-0-0-x"]).isEmpty)
}

private func exerciseSiteChoices() {
  func page(site: Bool?, host: Bool?) -> PageFilter {
    PageFilter(
      site: "example.nl", host: "shop.example.nl", on: host ?? site ?? true, decidedBy: .global,
      siteOn: site, hostOn: host)
  }
  typealias Edit = SiteChoice.Edit
  func edits(_ page: PageFilter, general: Bool = true, exact: Bool, on: Bool) -> [Edit] {
    SiteChoice.edits(page, general: general, exact: exact, on: on)
  }
  precondition(edits(page(site: nil, host: nil), exact: false, on: false) == [Edit(exact: false, on: false)])
  precondition(edits(page(site: false, host: nil), exact: false, on: true) == [Edit(exact: false, on: nil)])
  precondition(edits(page(site: nil, host: nil), general: false, exact: false, on: true) == [Edit(exact: false, on: true)])
  // One host can differ from its site, in both directions.
  precondition(edits(page(site: false, host: nil), exact: true, on: true) == [Edit(exact: true, on: true)])
  precondition(edits(page(site: nil, host: false), exact: true, on: true) == [Edit(exact: true, on: nil)])
  // A choice for the site must not stay hidden behind the one for the host.
  precondition(
    edits(page(site: nil, host: false), exact: false, on: true)
      == [Edit(exact: false, on: nil), Edit(exact: true, on: nil)])
}

/// The real lists, library and settings, through the calls the app makes.
@MainActor
private func exerciseFilters() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
  defer { try? FileManager.default.removeItem(at: directory) }
  let shipped = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
    .appendingPathComponent("resources")
  let folders = PageFilters.Folders(data: directory, shipped: shipped)
  let root = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: root, folders: folders)
  browser.filters.network(metered: true, online: false)
  let space = browser.side.spaceId
  let prepared = await browser.filters.prepare(space)
  precondition(prepared, "The shipped rules must open without a network.")
  let core = await browser.filters.open()!
  let url = "https://news.example.nl/today"
  // WebKit's lists block the requests. The policy decides per page whether
  // they apply, which scripts go in and which pages are dangerous.
  func contents(_ files: [RuleFile]) throws -> String {
    try files.map { try String(contentsOfFile: $0.path, encoding: .utf8) }.joined()
  }
  let files = try core.webkitFiles(space: space)
  let shared = try contents(files)
  precondition(shared.contains("criteo") && shared.contains("ignore-previous-rules"))
  let none = try core.webkitPrivateRules(space: space)
  precondition(none.isEmpty)
  func scripts(_ space: String) -> MobileDocument { core.document(space: space, url: url, top: url) }
  precondition(core.active(space: space, top: url) && scripts(space).generic)

  // Ordinary Spaces share a window. Each keeps its own choice, whichever
  // one is in front or was used last.
  let quiet = try root.createSpace(title: "Unfiltered")
  try root.setSpaceFiltering(space: quiet, on: false)
  for _ in 0..<2 {
    for (id, on) in [(space, true), (quiet, false)] {
      let prepared = await browser.filters.prepare(id)
      precondition(prepared)
      precondition(core.active(space: space, top: url) && !core.active(space: quiet, top: url))
      precondition(scripts(space).generic && !scripts(quiet).generic)
      precondition(core.active(space: id, top: url) == on)
    }
  }

  // The switch in the shield, for the site and then for one host.
  let page = BrowserPage(preview: webAddress(url: url)!)
  page.space = space
  let driver = TestDriver()
  page.driver = driver
  func settle() async {
    await browser.drain()
    for _ in 0..<100 where driver.requests == 0 { try? await Task.sleep(for: .milliseconds(20)) }
  }
  precondition(browser.filters.page(space, url: url)?.site == "example.nl")
  browser.block(false, on: page, exact: false)
  await settle()
  precondition(driver.requests == 1 && !core.active(space: space, top: url))
  precondition(!scripts(space).generic)
  precondition(browser.filters.settings(space)?.sites.map(\.host) == ["example.nl"])
  browser.block(true, on: page, exact: false)
  await browser.drain()
  precondition(core.active(space: space, top: url))
  precondition(browser.filters.settings(space)?.sites.isEmpty == true)

  // A Space's own rules stay out of the shared files.
  let child = try root.createIsolated(title: "Work")
  let window = Browsing(session: child, folders: folders)
  let own = window.side.spaceId
  let marker = "own-rule-4e2a.example"
  let errors = try child.saveEditedRules(space: own, opened: "", text: "||\(marker)^")
  precondition(errors.isEmpty)
  let ready = await window.filters.prepare(own)
  precondition(ready)
  let inner = await window.filters.open()!
  let lists = try inner.webkitPrivateRules(space: own)
  precondition(lists.count == 1 && lists[0].json.contains("own-rule-4e2a"))
  let after = try contents(inner.webkitFiles(space: own))
  precondition(!after.contains("own-rule-4e2a") && after.contains("criteo"))
  let store = FileManager.default.enumerator(
    at: directory.appendingPathComponent("blocking"), includingPropertiesForKeys: nil)!
  for case let file as URL in store {
    let data = (try? Data(contentsOf: file)) ?? Data()
    precondition(data.range(of: Data(marker.utf8)) == nil, "\(file.path)")
  }
  // A lock that the window did not ask for takes the rules along as well.
  let epoch = window.filters.epoch
  try child.lock()
  window.refresh()
  precondition(window.side.locked && window.filters.epoch > epoch)
  precondition((try? inner.webkitPrivateRules(space: own)) == nil)
  let locked = await window.filters.prepare(own)
  precondition(!locked)
  window.dispose()
  let closed = await window.filters.open()
  precondition(closed == nil)
  browser.dispose()

  // No rules means no page, never an unfiltered one.
  let bare = Browsing(session: root)
  let usable = await bare.filters.prepare(space)
  precondition(!usable)
  let limits = filterCapabilities(engine: .webKit).limits
  precondition(limits.hasPrefix("WebKit can’t ") && limits.contains("count what it blocks"))
}

private func exerciseWebHistoryVisits() {
  let origin = "https://shop.test"
  let receipt = origin + "/receipt"
  let review = origin + "/review"
  var policy = WebNavigation()
  let slot = NSObject()
  let submitted = NSObject()
  let rewritten = NSObject()
  let separate = NSObject()

  precondition(policy.request(url: origin + "/submit", method: "POST", hasBody: true))
  policy.start(slot)
  policy.redirect(slot)
  precondition(policy.response(url: receipt))
  precondition(policy.commit(slot, url: receipt, item: submitted) == false)
  precondition(policy.end(slot, committed: true))
  policy.record(rewritten, url: review, share: false)

  func visit(_ entry: AnyObject?, _ address: String, _ expected: Bool, traversal: Bool = true) {
    precondition(
      policy.request(url: address, method: "GET", hasBody: false, traversal: traversal))
    policy.start(slot)
    if traversal { precondition(!policy.permitsFile(url: address)) }
    precondition(policy.commit(slot, url: address, item: entry) == expected)
    precondition(policy.end(slot, committed: true))
  }

  visit(separate, review, true, traversal: false)
  visit(rewritten, review, false)
  visit(submitted, receipt, false)
  visit(nil, review, false)
  visit(NSObject(), review, false)
  visit(separate, review, true)

  // A failed load keeps WebKit's back list. Drop the page, the load and a
  // queued request, but still tell the two visits to this address apart.
  let shown = policy.document!
  let failed = NSObject()
  precondition(policy.request(url: origin + "/down", method: "GET", hasBody: false))
  policy.start(failed)
  precondition(policy.request(url: review, method: "GET", hasBody: false))
  policy.fail()
  precondition(!policy.loading && policy.document == nil && policy.suspended == nil)
  precondition(!policy.resume(shown))
  precondition(policy.commit(failed, url: origin + "/down", item: separate) == nil)
  precondition(!policy.end(failed, committed: false))
  visit(rewritten, review, false)
  visit(separate, review, true)

  // The web process can also stop after a commit. A request queued before
  // that can't vouch for a later load.
  precondition(policy.request(url: review, method: "GET", hasBody: false))
  policy.fail()
  precondition(policy.document == nil && policy.suspended == nil)
  policy.start(slot)
  precondition(policy.commit(slot, url: review, item: NSObject()) == false)
  precondition(policy.end(slot, committed: true))
  visit(rewritten, review, false)
  visit(separate, review, true)

  policy.record(separate, url: origin + "/step", share: true)
  visit(separate, origin + "/step#notes", true)
  visit(separate, review, false)
  visit(separate, origin + "/step", false)
}

private func exerciseWebNavigation() {
  exerciseWebHistoryVisits()
  let page = "https://site.test/"
  let form = "https://site.test/form"
  let next = "https://site.test/next"
  let download = "https://site.test/archive"
  var policy = WebNavigation()
  let first = NSObject()
  let second = NSObject()

  precondition(!policy.request(url: "about:blank", method: "GET", hasBody: false))
  precondition(policy.request(url: page, method: "GET", hasBody: false))
  precondition(!policy.permitsFile(url: page))
  policy.start(first)
  precondition(policy.permitsFile(url: page))
  policy.redirect(first)
  precondition(policy.response(url: next))
  precondition(policy.commit(first, url: next + "#section") == true)
  precondition(policy.commit(first, url: next) == nil)
  precondition(!policy.permitsFile(url: next))
  precondition(policy.end(first, committed: true))
  precondition(!policy.end(first, committed: true))

  // WebKit can ask for policy on a new link before the old form is done.
  // Never apply that GET to the form or consume it on the earlier commit.
  precondition(policy.request(url: form, method: "POST", hasBody: true))
  policy.start(first)
  precondition(policy.request(url: next, method: "GET", hasBody: false))
  precondition(policy.response(url: form))
  precondition(!policy.permitsFile(url: form))
  precondition(policy.commit(first, url: form) == false)
  policy.start(second)
  precondition(!policy.end(first, committed: true))
  precondition(!policy.end(first, committed: false))
  precondition(policy.commit(first, url: next) == nil)
  precondition(policy.response(url: next))
  precondition(policy.commit(second, url: next) == true)
  precondition(policy.end(second, committed: true))

  // A response alone is not evidence that a different address was a redirect.
  precondition(policy.request(url: next, method: "GET", hasBody: false))
  policy.start(second)
  policy.redirect(first)
  precondition(policy.response(url: form))
  precondition(!policy.permitsFile(url: form))
  precondition(policy.commit(second, url: form) == false)
  precondition(policy.end(second, committed: true))

  // A redirect of a form stays private even if its final method is GET.
  precondition(policy.request(url: form, method: "POST", hasBody: true))
  policy.start(first)
  policy.redirect(first)
  precondition(policy.request(url: download, method: "GET", hasBody: false))
  precondition(policy.response(url: download))
  precondition(!policy.permitsFile(url: download))
  precondition(policy.commit(first, url: download) == false)
  precondition(policy.end(first, committed: true))

  precondition(policy.request(url: next, method: "GET", hasBody: false))
  policy.start(first)
  precondition(policy.commit(first, url: "https://unrelated.test/") == false)
  precondition(policy.end(first, committed: true))
  policy.start(nil)
  precondition(policy.response(url: page))
  precondition(policy.commit(nil, url: page) == false)
  precondition(policy.end(nil, committed: true))

  // A file response doesn't install a new document. The previous page
  // stays private, and only the original document's proof can restore it.
  let saved = policy.document!
  precondition(policy.request(url: download, method: "GET", hasBody: false))
  policy.start(first)
  precondition(policy.document == nil && policy.suspended == nil)
  precondition(policy.response(url: download))
  precondition(policy.permitsFile(url: download))
  precondition(policy.interceptFile())
  precondition(!policy.interceptFile())
  precondition(!policy.end(first, committed: false))
  precondition(!policy.resume(UUID()))
  precondition(policy.suspended == saved)
  precondition(policy.resume(saved))
  precondition(policy.document == saved && policy.suspended == nil)

  // A stopped load can restore that page. A late reply cannot restore
  // it over another navigation, even one targeting the same URL.
  precondition(policy.request(url: next, method: "GET", hasBody: false))
  policy.start(first)
  policy.stop()
  precondition(policy.suspended == saved && !policy.loading)
  precondition(policy.request(url: page, method: "GET", hasBody: false))
  policy.start(second)
  precondition(policy.loading && !policy.resume(saved))
  precondition(policy.commit(second, url: page) == true)
  precondition(policy.document != nil && policy.document != saved)
  precondition(policy.end(second, committed: true))
  precondition(!policy.resume(saved))
  let committed = policy.document!
  precondition(policy.request(url: next, method: "GET", hasBody: false))
  policy.start(first)
  precondition(policy.end(first, committed: false))
  precondition(policy.resume(committed))
}

@MainActor
private func exercisePasswordTips() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.openBrowser(directory: directory.path, storage: TestDeviceStorage())
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let child = Browsing(session: try session.createIsolated(title: "Separate"))
  defer { child.dispose() }
  let access = browser.access!
  precondition(browser.passwordPolicy.reason == .unconfigured)
  precondition(child.passwordPolicy.state == .off)
  precondition(!PasswordPolicy(state: .restricted, reason: .subset).allowsTips)
  precondition(!PasswordPolicy(state: .off, reason: .disabled).allowsTips)
  precondition(PasswordPolicy(state: .eligible, reason: .all).allowsTips)

  let tab = try session.openUrl(space: browser.side.spaceId, url: "https://first.example/login")
  browser.refresh()
  browser.select(tab.id)
  let page = browser.active!
  precondition(!browser.showsPasswordTip(on: page))
  browser.commit(page, url: tab.url, share: true)
  browser.finished(page, title: nil, success: true)
  await browser.drain()
  precondition(browser.showsPasswordTip(on: page))
  page.loading = true
  precondition(!browser.showsPasswordTip(on: page))
  page.loading = false
  page.committed = false
  precondition(!browser.showsPasswordTip(on: page))
  browser.commit(page, url: "http://second.example/", share: true)
  browser.finished(page, title: nil, success: true)
  await browser.drain()
  precondition(!browser.showsPasswordTip(on: page))
  browser.commit(page, url: tab.url, share: true)
  browser.finished(page, title: nil, success: true)
  await browser.drain()
  precondition(browser.showsPasswordTip(on: page))

  browser.sheet = .protections
  access.poll()
  let revision = access.passwordRevision
  precondition(revision != nil)
  try await access.setPasswordTips(false)
  precondition(access.passwordRevision != revision)
  precondition(browser.passwordPolicy.reason == .device && child.passwordPolicy.reason == .device)
  precondition(!browser.showsPasswordTip(on: page))
  try await access.setPasswordTips(true)
  precondition(browser.showsPasswordTip(on: page) && !child.passwordPolicy.allowsTips)
  try session.lock()
  precondition(browser.passwordPolicy.reason == .locked)
  precondition(!browser.showsPasswordTip(on: page))
}

@MainActor
func exerciseBrowser() async throws {
  try await exercisePasswordTips()
  try exerciseSidebarUpdates()
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let store = TestDeviceStorage()
  let session = try Session.openBrowser(directory: directory.path, storage: store)
  let record = try String(
    contentsOf: directory.appendingPathComponent("local.mellow.json"), encoding: .utf8)
  precondition(record.contains("mellowDevice") && !record.contains("endpoint"))
  try session.lock()
  try session.unlock()
  let browser = Browsing(session: session)
  let home = browser.side.spaceId

  exerciseRuleSets()
  exerciseSiteChoices()
  try await exerciseFilters()
  exerciseWebNavigation()

  let remote = try session.openUrl(space: home, url: "https://first.example/test")
  browser.refresh()
  precondition(browser.pages.isEmpty && browser.selected.isEmpty)
  browser.toggleMedia(in: remote.id)
  precondition(browser.mediaSuspended(in: remote.id) && browser.pages.isEmpty)
  browser.select(remote.id)
  precondition(browser.active?.mediaSuspended == true)
  browser.toggleMedia(in: remote.id)
  precondition(browser.active?.mediaSuspended == false)
  let original = browser.active!
  precondition(original.activeOrigin == nil)
  browser.commit(original, url: remote.url, share: true)
  browser.finished(original, title: "Reference", success: true)
  precondition(original.activeOrigin == "https://first.example")
  await browser.drain()
  precondition(browser.row?.title == "Reference")
  precondition(session.recent().first?.url == remote.url)
  browser.commit(original, url: "https://first.example/form", share: false)
  browser.finished(original, title: "Form results", success: true)
  precondition(original.activeOrigin == "https://first.example")
  await browser.drain()
  precondition(browser.row?.url == remote.url && browser.row?.title == "Reference")
  original.input()
  _ = try session.navigate(
    tab: remote.id, expected: remote.navigationId, url: "https://first.example/other")
  browser.refresh()
  precondition(browser.active?.url == "https://first.example/other" && original.local)
  precondition(browser.selected == remote.id && browser.recovered.count == 1)
  let copy = browser.recovered[0]
  browser.select(copy)
  precondition(browser.active === original)
  precondition(!browser.showsPasswordTip(on: original))
  browser.reopenAddress(copy)
  await browser.drain()
  precondition(browser.side.rows.count == 1)
  browser.newSpace("Unrelated")
  await browser.drain()
  precondition(browser.recovered.isEmpty && browser.recovered(in: home) == [copy])
  browser.select(copy)
  browser.reopenAddress(copy)
  await browser.drain()
  precondition(browser.active == nil && browser.side.rows.isEmpty)
  browser.choose(home)
  await browser.drain()
  precondition(browser.active === original)
  browser.commit(original, url: "https://first.example/test", share: true)
  browser.finished(original, title: "Kept", success: true)
  original.input()
  browser.reopenAddress(copy)
  await browser.drain()
  precondition(browser.side.rows.count == 2 && browser.selected != remote.id)
  precondition(browser.pages[copy] === original && !original.closed)
  browser.close(browser.selected)
  await browser.drain()
  browser.select(copy)
  browser.close(browser.selected)
  precondition(browser.sheet == .close(browser.selected))
  browser.close(browser.selected, confirmed: true)
  precondition(original.closed)

  browser.submit("two.example")
  await browser.drain()
  let other = browser.selected
  precondition(browser.active?.url == "https://two.example/")
  try session.splitTabs(first: remote.id, second: other, stacked: true)
  browser.wide = true
  browser.refresh()
  precondition(browser.panes == [remote.id, other])
  precondition(browser.pages[remote.id]?.url == "https://first.example/other")
  browser.select(remote.id)
  await browser.drain()
  precondition(browser.panes.allSatisfy { browser.pages[$0] != nil })
  browser.wide = false
  precondition(browser.panes == [remote.id])
  let page = browser.active!
  try session.closeTab(tab: remote.id)
  browser.refresh()
  precondition(page.closed && browser.selected == "" && browser.layout == nil)
  browser.restore()
  await browser.drain()
  precondition(browser.selected != remote.id && !browser.selected.isEmpty)

  browser.newSpace("Reading")
  await browser.drain()
  let reading = browser.side.spaceId
  precondition(reading != home)
  browser.edit(.newFolder, reading, "Weekend")
  await browser.drain()
  let target = browser.side.rows.first!.id
  browser.incoming("file:///example")
  precondition(browser.preview == nil)
  browser.incoming("https://private.example")
  let preview = browser.preview!
  browser.commit(preview, url: "https://private.example/a", share: true)
  browser.finished(preview, title: "Private", success: true)
  browser.dismissPreview(foreground: true)
  precondition(preview.closed && browser.offered == nil)
  precondition(session.findTabs(space: reading, query: "private", limit: 5).isEmpty)
  precondition(!session.recent().contains { $0.host == "private.example" })
  browser.incoming("https://private.example")
  browser.commit(browser.preview!, url: "https://private.example/form", share: false)
  browser.finished(browser.preview!, title: "Posted", success: true)
  browser.dismissPreview(keep: true, foreground: true)
  precondition(browser.offered == nil && browser.sheet == nil)
  browser.incoming("https://kept.example")
  browser.commit(browser.preview!, url: "https://kept.example/redirect", share: true)
  precondition(!browser.preview!.canReopen)
  browser.finished(browser.preview!, title: "Keep", success: true)
  browser.dismissPreview(keep: true, foreground: true)
  precondition(browser.sheet == .keep)
  let offer = browser.offered!
  offer.ordinary(reading)
  offer.keep(offer.chosen!, folder: target)
  await browser.drain()
  precondition(
    browser.row?.parentId == target && browser.row?.url == "https://kept.example/redirect")
  precondition(browser.side.visible([target]).count == 1)
  let source = directory.appendingPathComponent("zen-sessions.json")
  let bytes = Data(
    """
    {"spaces":[{"uuid":"s","name":"Travel journal"}],
     "tabs":[{"zenSyncId":"p","zenEssential":true,"entries":[{"url":"https://lake.test/next"}],
       "_zenPinnedInitialState":{"entry":{"url":"https://lake.test/"}}},
       {"zenSyncId":"a","zenWorkspace":"s","entries":[{"url":"https://ridge.test/"}]}]}
    """.utf8)
  try bytes.write(to: source)
  let count = browser.side.spaces.count
  browser.reviewZen([source])
  browser.sheet = nil
  await browser.drain()
  precondition(browser.transfer == nil && browser.side.spaces.count == count)
  browser.reviewZen([source])
  await browser.drain()
  guard case .review(let report) = browser.transfer else { fatalError("Missing import review") }
  precondition(report.pins.count == 1 && report.tabs == 1 && report.essentials == 1)
  browser.sheet = nil
  do {
    _ = try session.confirmZen(ticket: report.ticket, useCurrent: [])
    fatalError("A cancelled review was accepted.")
  } catch let error as LabError { precondition(error.userMessage.contains("Review")) }
  let pages = browser.pages.count
  browser.reviewZen([source])
  await browser.drain()
  browser.importZen([report.pins.first!.tab])
  await browser.drain()
  precondition(browser.pages.count == pages && browser.selected.isEmpty && browser.sheet == nil)
  precondition(browser.side.spaceName == "Travel journal" && browser.reveal)
  precondition(browser.side.essentials.first?.url == "https://lake.test/next")
  precondition(browser.side.rows.first?.url == "https://ridge.test/")
  browser.showBeforeImport(reading)
  await browser.drain()
  guard case .previous(let saved) = browser.transfer else { fatalError("Missing recovery copy") }
  precondition(saved.rows.first?.id == target && saved.spaces.count == count)
  browser.deleteBeforeImport()
  await browser.drain()
  let backup = try session.beforeImport(space: reading)
  let final = try Data(contentsOf: source)
  precondition(backup == nil && final == bytes && browser.side.spaces.count == count + 1)
  browser.reviewZen([source])
  await browser.drain()
  guard case .review(let same) = browser.transfer else { fatalError("Missing repeated review") }
  precondition(!same.canImport && same.existing == 3)
  browser.sheet = nil
  let large = directory.appendingPathComponent("oversize")
  try Data().write(to: large)
  let file = try FileHandle(forWritingTo: large)
  try file.truncate(atOffset: UInt64(zenFileLimit()) + 1)
  try file.close()
  browser.reviewZen([large])
  await browser.drain()
  guard case .problem(let message) = browser.transfer else { fatalError("Oversized file accepted") }
  precondition(message.contains("32 MB"))
  browser.settings { $0.appearance = "Dusk" }
  browser.submit("https://lake.test/draft")
  await browser.drain()
  let draftBeforeHiding = browser.active!
  draftBeforeHiding.input()
  browser.hide()
  await browser.drain()
  precondition(!browser.side.locked && browser.active === draftBeforeHiding)
  precondition(draftBeforeHiding.edited && !draftBeforeHiding.closed)
  browser.hide(confirmed: true)
  await browser.drain()
  precondition(draftBeforeHiding.closed)
  precondition(browser.pages.isEmpty && browser.side.locked)
  browser.resume()
  await browser.drain()
  precondition(!browser.side.locked && session.preferences().appearance == "Dusk")
  browser.dispose()
  try exerciseEngineDefaults()
  try await exerciseFollowPeer()
  try await exerciseRecoveredFullScreen()
  #if os(Linux)
    try await exerciseFailedSave()
    try await exerciseFailedSave(recover: false)
  #endif
  try await exerciseCoveredPanes()
  try await exerciseInactivePanes()
  try await exerciseSplitMap()
  try await exerciseRemovingPanes()
  try await exerciseSplitFocus()
  try await exerciseAddressTarget()
  try await exerciseQueuedRename()
  try await exerciseQueuedRelativeMove()
  try await exerciseNewTabSpace()
  try await exerciseTabPositions()
  try await exerciseSeenSplits()
  try await exerciseSeenFolderSplits()
  try await exerciseSplitWith()
  try await exerciseInPageHistory()
  try await exerciseSiteIcons()
  try await exerciseHistoryReader()
  try await exercisePageLinks()
  try await exerciseSiteQuestions()
  try await exerciseCapturePermissions()
  try await exerciseFileDownloads()
  try await exerciseReadyDownloads()
  try exerciseUploadCopies()
  try await exerciseUploadReview()
  try await exerciseAddressMoves()
  try await exerciseZenPartitions()
  try await exerciseZenOpenTabs()
  try await exerciseKeptLinks()
  try await exerciseIsolatedWindow()
  try await exerciseSpaceRow()
  try await exerciseLongSpaceRow()
  try await exerciseSpaceKeys()
  try await exerciseLockRequest()
  try await exerciseLateWrites()
  try await exerciseSiteReset()
  try await exerciseProtectedSiteStorage()
  try await exerciseRestoredDrafts()
  try await exerciseProtectedWindow()
  try await exerciseRestoredEssential()
  try await exerciseColdStart()
  try await exerciseArrivals()
  try await exerciseSidebarVisibility()
  print("Swift browser state checks passed")
}

private func exerciseEngineDefaults() throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let home = session.sidebar().spaceId
  let tab = try session.openUrl(space: home, url: "https://lake.test")
  _ = try session.perform(action: .globalEngine, selected: "", value: "Gecko")
  _ = try session.perform(action: .spaceEngine, selected: home, value: "Chromium")
  var side = session.workspace(space: home)
  precondition(side.engineInheritance(.globalEngine, target: "") == "Platform default")
  precondition(side.engineInheritance(.spaceEngine, target: home) == "Use global default")
  precondition(side.engineInheritance(.tabEngine, target: tab.id) == "Use Space default")
  precondition(side.item(tab.id)?.requested == "Chromium")
  try session.relocate(item: tab.id, placement: .essentials, anchor: "")
  side = session.workspace(space: home)
  precondition(side.engineInheritance(.tabEngine, target: tab.id) == "Use global default")
  precondition(WebKitRuntime.requested(side.item(tab.id)) == "Requested engine · Gecko")
  _ = try session.perform(action: .tabEngine, selected: tab.id, value: "WebKit")
  precondition(WebKitRuntime.requested(session.workspace(space: home).item(tab.id)) == nil)
  _ = try session.perform(action: .globalEngine, selected: "", value: "Inherit")
  _ = try session.perform(action: .tabEngine, selected: tab.id, value: "Inherit")
  precondition(WebKitRuntime.requested(session.workspace(space: home).item(tab.id)) == nil)
  precondition(
    WebKitRuntime.label(framework: "WebKit.framework", version: "8618.2.3") == "WebKit build 8618.2.3"
  )
  precondition(WebKitRuntime.label(framework: "MellowNext.app", version: "1.0") == "WebKit")
  for value in [nil, "", "unknown", "8\nGecko", String(repeating: "1", count: 65)] {
    precondition(WebKitRuntime.label(framework: "WebKit.framework", version: value) == "WebKit")
  }
}

@MainActor
private func exerciseFollowPeer() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let start = "https://lake.test/first"
  let next = "https://other.test/"
  browser.submit(start)
  await browser.drain()
  let page = browser.active!
  browser.commit(page, url: start, share: true)
  browser.finished(page, title: "First", success: true)
  await browser.drain()
  let tab = session.currentVisit(tab: page.tab)!
  _ = try session.navigate(tab: tab.id, expected: tab.navigationId, url: next)
  browser.refresh()
  precondition(browser.row?.url == next && browser.active?.url == next)
  precondition(page.closed && browser.previousPage(tab.id) == nil)
  let followed = browser.active!
  browser.commit(followed, url: "https://m.other.test/", share: true)
  browser.finished(followed, title: "Phone", success: true)
  await browser.drain()
  precondition(session.currentVisit(tab: tab.id)?.url == next)
  followed.document?.localAction()
  browser.commit(followed, url: next, share: true)
  await browser.drain()
  browser.close(tab.id)
  await browser.drain()
  let key = session.savedTabs(space: browser.side.spaceId).first!.token
  let another = try session.openUrl(space: browser.side.spaceId, url: start)
  try session.closeTab(tab: another.id)
  browser.refresh()
  browser.restore(token: key)
  await browser.drain()
  precondition(browser.row?.url == next && browser.selected != tab.id)
  precondition(session.savedTabs(space: browser.side.spaceId).first?.url == start)
}

// Stands in for a mounted WKWebView. A request counts every call that
// would make WebKit load a document again.
@MainActor
private final class TestDriver: PageDriver {
  private(set) var showing = false
  private(set) var shown = 0
  private(set) var requests = 0
  var fullScreen = false
  private(set) var fullScreenExits = 0
  private(set) var destroyed = false

  func load(_ address: String) { requests += 1 }
  func back() { requests += 1 }
  func forward() { requests += 1 }
  func reload() { requests += 1 }
  func stop() {}
  func find(_ text: String, reverse: Bool) {}
  func active(_ visible: Bool) {
    precondition(!destroyed)
    if visible && !showing { shown += 1 }
    showing = visible
  }
  var finishing: (@MainActor @Sendable () -> Void)?
  func leaveFullScreen(_ completion: (@MainActor @Sendable () -> Void)?) {
    fullScreenExits += 1
    finishing = completion
  }

  func finishExit() {
    fullScreen = false
    let done = finishing
    finishing = nil
    done?()
  }
  func updatePlayback() {}
  func destroy() {
    showing = false
    destroyed = true
  }
}

// A pane mounts its page again after a rotation or a new split.
@MainActor
private func mount(
  _ page: BrowserPage, in browser: Browsing, foreground: Bool = true
) -> TestDriver {
  let driver = (page.driver as? TestDriver) ?? TestDriver()
  page.driver = driver
  driver.active(browser.canPresent(page, foreground: foreground))
  return driver
}

@MainActor
func exerciseReconnectSplit(directory: String, profile: String) async throws {
  let session = try Session.open(directory: directory, profile: profile)
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  browser.wide = true

  func refreshed(_ step: String, _ matches: (Sidebar) -> Bool) -> Sidebar {
    let deadline = ProcessInfo.processInfo.systemUptime + 20
    repeat {
      browser.refresh()
      let side = browser.side
      if side.pending == 0 && side.conflicts == 0 && matches(side) { return side }
      Thread.sleep(forTimeInterval: 0.01)
    } while ProcessInfo.processInfo.systemUptime < deadline
    preconditionFailure("Timed out during the split reconnect (\(step)).")
  }

  let first = refreshed("first tab") {
    $0.connected && $0.rows.count == 1 && $0.rows.first?.url == "https://ferry.test/pier"
  }
  let a = first.rows[0].id
  browser.select(a)
  let page = browser.active!
  browser.commit(page, url: page.url, share: true)
  browser.finished(page, title: nil, success: true)
  await browser.drain()
  let driver = mount(page, in: browser)
  let document = page.captureDocument
  let requests = driver.requests
  precondition(browser.selected == a && browser.panes == [a] && browser.layout == nil)
  precondition(page.canReopen && driver.showing)

  func checkLoadedPane() {
    precondition(browser.pages[a] === page && page.captureDocument == document)
    precondition(page.canReopen && page.driver === driver && !driver.destroyed)
    precondition(driver.showing && driver.requests == requests)
    precondition(browser.canPresent(page, foreground: true))
  }

  session.setOnline(online: false)
  _ = refreshed("offline") { !$0.connected && $0.status == "Offline" }
  try BindingSmoke.meet("offline \(a)")

  session.setOnline(online: true)
  let joined = refreshed("split received") {
    $0.connected && $0.rows.count == 2 && $0.rows.allSatisfy(\.split)
  }
  let b = joined.rows.first { $0.url == "https://ferry.test/cove" }!.id
  let split = browser.layout!
  precondition(browser.selected == a && browser.active === page && browser.panes == [a, b])
  checkLoadedPane()
  precondition(browser.pages[b] == nil)
  try BindingSmoke.meet("reconnected \(joined.sequence) \(split.revision)")

  browser.select(b, keepingPair: true)
  await browser.drain()
  precondition(browser.selected == b && browser.panes == [a, b])
  let opened = browser.pages[b]!
  precondition(browser.active === opened && opened.loading && !opened.committed)
  checkLoadedPane()
}

@MainActor
private func exerciseRecoveredFullScreen() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let notice = "Your edits are in Recovered on this device."

  func open(_ address: String) async -> (BrowserPage, TestDriver) {
    browser.message = nil
    browser.submit(address)
    await browser.drain()
    let page = browser.active!
    browser.commit(page, url: address, share: true)
    browser.finished(page, title: "Video", success: true)
    await browser.drain()
    return (page, mount(page, in: browser))
  }

  // A remote close leaves the draft in the selected pane.
  let (closed, closedVideo) = await open("https://lake.test/closed")
  closed.input()
  try session.closeTab(tab: closed.tab)
  browser.refresh()
  precondition(browser.active === closed && browser.recovered == [browser.selected])
  precondition(closed.local && closed.edited && !closed.closed && browser.message == notice)
  precondition(closedVideo.fullScreenExits == 1 && closedVideo.showing)
  precondition(closedVideo.requests == 0 && !closedVideo.destroyed)

  // A remote navigation gives the pane to the new address.
  let (moved, movedVideo) = await open("https://lake.test/moved")
  moved.input()
  var visit = session.currentVisit(tab: moved.tab)!
  _ = try session.navigate(
    tab: visit.id, expected: visit.navigationId, url: "https://lake.test/next")
  browser.refresh()
  precondition(browser.selected == visit.id && browser.active !== moved)
  precondition(browser.active?.url == "https://lake.test/next" && browser.message == notice)
  precondition(moved.local && moved.edited && !moved.closed && browser.recovered.count == 2)
  precondition(movedVideo.fullScreenExits == 1 && movedVideo.requests == 0)

  // Without a draft, the same navigation replaces the page quietly.
  let (clean, cleanVideo) = await open("https://lake.test/clean")
  visit = session.currentVisit(tab: clean.tab)!
  _ = try session.navigate(
    tab: visit.id, expected: visit.navigationId, url: "https://lake.test/last")
  browser.refresh()
  precondition(clean.closed && cleanVideo.destroyed && cleanVideo.fullScreenExits == 0)
  precondition(browser.active?.url == "https://lake.test/last" && browser.message == nil)
  precondition(browser.recovered.count == 2 && closedVideo.fullScreenExits == 1)
}

#if os(Linux)
  // Refuse journal writes in one disposable profile, as a full disk would.
  // Python opens the database so the Swift build needs no SQLite package.
  private func rejectWrites(_ reject: Bool, in directory: URL) throws {
    let script = """
      import pathlib, sqlite3, sys
      (path,) = pathlib.Path(sys.argv[1]).glob("*.sqlite")
      db = sqlite3.connect(path.as_uri() + "?mode=rw", uri=True, isolation_level=None)
      db.execute(
          "CREATE TRIGGER smoke_reject BEFORE INSERT ON journal "
          "BEGIN SELECT RAISE(FAIL, 'test write failure'); END"
          if sys.argv[2] == "reject"
          else "DROP TRIGGER smoke_reject"
      )
      db.close()
      """
    let python = Process()
    python.executableURL = URL(fileURLWithPath: "/usr/bin/env")
    python.arguments = [
      "python3", "-I", "-c", script, directory.path, reject ? "reject" : "allow",
    ]
    try python.run()
    python.waitUntilExit()
    precondition(python.terminationStatus == 0, "Couldn't change the test write failure")
  }

  @MainActor
  private func exerciseFailedSave(recover: Bool = true) async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let session = try Session.open(directory: directory.path, profile: nil)
    let browser = Browsing(session: session)
    defer { browser.dispose() }
    let saved = "https://lake.test/saved"
    let unsaved = "https://lake.test/unsaved"
    browser.submit(saved)
    await browser.drain()
    let page = browser.active!
    let view = mount(page, in: browser)
    browser.commit(page, url: saved, share: true)
    browser.finished(page, title: "Saved", success: true)
    await browser.drain()
    let visit = session.currentVisit(tab: page.tab)!

    func checkShared() {
      let row = browser.side.item(page.tab)
      precondition(row?.url == saved && row?.title == "Saved")
      precondition(session.currentVisit(tab: page.tab)?.navigationId == visit.navigationId)
      precondition(session.recent().map(\.url) == [saved])
    }
    checkShared()

    if !recover {
      try rejectWrites(true, in: directory)
      browser.inPage(page, url: unsaved, title: nil)
      browser.write(onFinish: {
        precondition(page.document?.addressUnsaved() == true)
        precondition(page.pendingAddresses == 1 && page.url == saved)
        precondition(!page.addressUnsaved && browser.message == nil)
      }, { _ in
        try rejectWrites(false, in: directory)
      })
      browser.commit(page, url: saved, share: true)
      browser.finished(page, title: "Saved", success: true)
      await browser.drain()
      precondition(page.pendingAddresses == 0 && !page.addressUnsaved && browser.message == nil)
      checkShared()
    }

    try rejectWrites(true, in: directory)
    do {
      _ = try session.navigate(tab: visit.id, expected: visit.navigationId, url: unsaved)
      fatalError("The test write failure had no effect")
    } catch LabError.Save {}
    if recover {
      browser.commit(page, url: unsaved, share: true)
    } else {
      browser.inPage(page, url: unsaved, title: "Unsaved")
    }
    browser.trim(0, parked: true)
    precondition(browser.active === page && !page.closed)
    browser.finished(page, title: "Unsaved", success: true)
    await browser.drain()
    try rejectWrites(false, in: directory)
    precondition(page.url == unsaved && !page.edited && page.addressUnsaved)
    precondition(browser.message == "Couldn’t save the new address. Copy it before closing this page.")
    precondition(browser.hasLocalEdits)
    checkShared()

    // No tab has this address, so a parked window must keep its page.
    browser.trim(0, parked: true)
    precondition(browser.active === page && !page.closed && !view.destroyed)
    checkShared()

    if !recover {
      let retry = "https://lake.test/retry"
      browser.commit(page, url: retry, share: true)
      browser.finished(page, title: "Retry", success: true)
      await browser.drain()
      precondition(session.currentVisit(tab: page.tab)?.url == retry)
      precondition(!page.addressUnsaved && !browser.hasLocalEdits)
      browser.trim(0, parked: true)
      precondition(page.closed && view.destroyed)
      precondition(browser.message == nil, "A successful commit should dismiss its save warning")
      return
    }

    // Another caller closes the tab, as a peer would.
    try session.closeTab(tab: page.tab)
    browser.refresh()
    precondition(browser.recovered == [browser.selected] && browser.active === page)
    precondition(page.local && !page.closed && !view.destroyed && view.requests == 0)
    precondition(page.url == unsaved && browser.side.rows.isEmpty)
    precondition(session.savedTabs(space: browser.side.spaceId).map(\.url) == [saved])
    precondition(session.recent().map(\.url) == [saved])
  }
#endif

@MainActor
private func exerciseSplitMap() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.openBrowser(directory: directory.path, storage: TestDeviceStorage())
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let space = browser.side.spaceId
  func open(_ name: String) throws -> String {
    try session.openUrl(space: space, url: "https://lake.test/\(name)").id
  }
  // The tabs have different sidebar and pane orders, with an unrelated tab in between.
  let c = try open("c")
  let other = try open("other")
  let a = try open("a")
  let b = try open("b")
  try session.splitTabs(first: a, second: b, stacked: false)
  try session.splitTabs(first: b, second: c, stacked: true)
  let grid = session.layout(tab: a)!
  try session.setDivider(
    grid: grid.gridId, expected: grid.revision, divider: grid.dividers[0].id,
    percent: 35, stacked: false)
  browser.refresh()
  let side = browser.side
  func lines(_ width: CGFloat) -> [SidebarLine] {
    side.lines(folded: [], width: width, layout: session.layout)
  }
  let outline = lines(240)
  precondition(outline.map(\.id) == [c, other] && outline[1].map == nil)
  let map = outline[0].map!
  precondition(map.cells.map(\.id) == [a, b, c])
  precondition(map.cells[0].frame == CGRect(x: 0, y: 0, width: 84, height: map.height))
  precondition(map.cells[1].frame == CGRect(x: 84, y: 0, width: 156, height: map.height / 2))
  precondition(map.cells[2].frame.minY == map.height / 2 && map.cells[2].frame.maxY == map.height)
  precondition(lines(100)[0].map?.cells[0].frame.width == 44)
  precondition(lines(87).map(\.id) == side.rows.map(\.id))
  for wide in [false, true] {
    browser.wide = wide
    for cell in map.cells {
      browser.select(cell.id)
      precondition(browser.selected == cell.id && browser.panes.contains(cell.id))
    }
  }

  // The drop spans the whole map, even over the lower half of a top cell.
  let pickup = browser.pickup(side.item(other)!)
  func drop(_ line: SidebarLine, _ x: CGFloat, _ y: CGFloat) -> (
    placement: DropTarget, anchor: String
  ) {
    line.destination(
      for: pickup, tile: false, rtl: false, at: CGPoint(x: x, y: y),
      size: CGSize(width: 240, height: map.height))!
  }
  for x: CGFloat in [12, 210] {
    precondition(drop(outline[0], x, map.height * 0.4) == (.before, c))
    precondition(drop(outline[0], x, map.height * 0.6) == (.after, c))
  }
  let above = drop(outline[0], 210, map.height * 0.4)
  try pickup.place(in: session, above.placement, above.anchor)
  let contiguous = session.workspace(space: space)
  precondition(contiguous.rows.map(\.id) == [other, c, a, b])
  let line = contiguous.lines(folded: [], width: 240, layout: session.layout)[1]
  precondition(drop(line, 210, map.height * 0.4) == (.before, c))
  let below = drop(line, 12, map.height / 2)
  precondition(below == (.after, b))
  try TabPickup(contiguous.item(other)!, in: contiguous).place(
    in: session, below.placement, below.anchor)
  precondition(session.workspace(space: space).rows.map(\.id) == [c, a, b, other])

  browser.refresh()
  let beforeMove = session.layout(tab: a)!
  let dragged = browser.pickup(browser.side.item(b)!, mapCell: true)
  precondition(dragged.tabs.map(\.id) == [b])
  precondition(dragged.picks.map(\.id) == [c, a, b])
  browser.place(dragged, .after, other)
  await browser.drain()
  precondition(session.workspace(space: space).rows.map(\.id) == [other, c, a, b])
  precondition(session.layout(tab: a) == beforeMove)

  let resized = session.layout(tab: a)!
  try session.swapPane(grid: grid.gridId, expected: resized.revision, tab: a)
  precondition(lines(240).map(\.id) == side.rows.map(\.id))
  let folder = try session.perform(action: .newFolder, selected: space, value: "Pack")
  try session.relocate(item: c, placement: .inside, anchor: folder)
  let moved = session.workspace(space: space)
  precondition(moved.item(c)!.split)
  for folded: Set<String> in [[], [folder]] {
    let rows = moved.lines(folded: folded, width: 240, layout: session.layout)
    precondition(rows.map(\.row) == moved.visible(folded) && rows.allSatisfy { $0.map == nil })
  }
}

@MainActor
private func exerciseRemovingPanes() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.openBrowser(directory: directory.path, storage: TestDeviceStorage())
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let home = browser.side.spaceId
  browser.wide = true
  let a = try session.openUrl(space: home, url: "https://lake.test/first").id
  let b = try session.openUrl(space: home, url: "https://lake.test/draft").id
  let c = try session.openUrl(space: home, url: "https://lake.test/third").id
  try session.splitTabs(first: a, second: b, stacked: false)
  browser.refresh()
  browser.select(b)
  let draft = browser.active!
  draft.input()
  let target = browser.side.item(b)!.pick
  browser.dock(browser.pickup(browser.side.item(c)!), on: target, edge: .bottom)
  await browser.drain()
  precondition(browser.selected == b && browser.panes == [b, c])
  precondition(browser.visibleDivider?.vertical == true)

  let grid = browser.layout!
  let outside = try session.openUrl(space: home, url: "https://lake.test/outside").id
  let other = try session.openUrl(space: home, url: "https://lake.test/other").id
  try session.splitTabs(first: outside, second: other, stacked: true)
  browser.refresh()
  let foreign = browser.pickup(browser.side.item(outside)!)
  precondition(browser.splitDestination(foreign, on: b) == nil)
  let own = browser.pickup(browser.side.item(c)!)
  browser.dock(own, on: browser.side.item(b)!.pick, edge: .left)
  await browser.drain()
  let nested = browser.layout!
  precondition(browser.panes == [c, b] && nested.pair.dividerId == grid.pair.dividerId)
  precondition(!nested.pair.vertical && browser.active === draft)
  browser.removeSplit(nested, only: b)
  await browser.drain()
  precondition(browser.layout == nil && browser.active === draft && draft.edited)
  let pair = session.layout(tab: a)!
  precondition(pair.panes.map(\.tab) == [a, c])
  browser.removeSplit(nested)
  await browser.drain()
  precondition(browser.message != nil && session.layout(tab: c)?.revision == pair.revision)
  browser.removeSplit(pair)
  await browser.drain()
  precondition(session.layout(tab: a) == nil && session.layout(tab: c) == nil)
  precondition(browser.active === draft && draft.edited && !draft.closed)
}

// A peer closes, resizes or turns panes while two of them are on screen.
@MainActor
private func exerciseSplitFocus() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.openBrowser(directory: directory.path, storage: TestDeviceStorage())
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let home = browser.side.spaceId
  browser.wide = true
  func open(_ name: String) throws -> String {
    try session.openUrl(space: home, url: "https://lake.test/\(name)").id
  }
  func load(_ id: String) -> (BrowserPage, TestDriver) {
    let page = browser.pages[id]!
    browser.commit(page, url: page.url, share: true)
    browser.finished(page, title: "Pane", success: true)
    return (page, mount(page, in: browser))
  }
  func resize(_ index: Int, to percent: UInt8, stacked: Bool) throws {
    let grid = session.layout(tab: browser.selected)!
    try session.setDivider(
      grid: grid.gridId, expected: grid.revision, divider: grid.dividers[index].id,
      percent: percent, stacked: stacked)
    browser.refresh()
  }

  // A peer closes the selected pane. Its neighbour keeps its page and draft
  // and takes the focus without a new request.
  do {
    let a = try open("a")
    let b = try open("b")
    try session.splitTabs(first: a, second: b, stacked: false)
    browser.refresh()
    browser.select(a)
    let (gone, _) = load(a)
    let (kept, keptView) = load(b)
    await browser.drain()
    kept.input()
    browser.message = nil
    precondition(browser.panes == [a, b] && browser.selected == a)
    try session.closeTab(tab: a)
    browser.refresh()
    precondition(browser.selected == b && browser.panes == [b] && browser.layout == nil)
    precondition(browser.active === kept && kept.edited && !kept.local && !kept.closed)
    precondition(gone.closed && browser.recovered.isEmpty && browser.message == nil)
    precondition(browser.canPresent(kept, foreground: true))
    precondition(keptView.requests == 0 && keptView.showing && !keptView.destroyed)
    await browser.drain()
    precondition(browser.pages[b] === kept && session.preferences().selectedTab == b)
  }

  // A draft in the closed pane stays selected as a Recovered copy.
  do {
    let a = try open("c")
    let b = try open("d")
    try session.splitTabs(first: a, second: b, stacked: false)
    browser.refresh()
    browser.select(a)
    let (draft, _) = load(a)
    await browser.drain()
    draft.input()
    try session.closeTab(tab: a)
    browser.refresh()
    precondition(browser.active === draft && draft.local && draft.edited && !draft.closed)
    precondition(browser.recovered == [browser.selected] && browser.pages[b] != nil)
  }

  // In a larger grid the neighbour takes the focus in the grid as it is now.
  // A pane that comes into view has no page until it is opened.
  do {
    let a = try open("e")
    let b = try open("f")
    let c = try open("g")
    try session.splitTabs(first: a, second: b, stacked: false)
    try session.splitTabs(first: b, second: c, stacked: true)
    browser.refresh()
    browser.select(a)
    let (kept, keptView) = load(b)
    await browser.drain()
    precondition(browser.panes == [a, b])
    try session.closeTab(tab: a)
    browser.refresh()
    precondition(browser.selected == b && browser.active === kept && browser.pages[c] == nil)
    precondition(browser.layout?.revision == session.layout(tab: b)?.revision)
    precondition(keptView.requests == 0 && !keptView.destroyed)
    await browser.drain()
  }

  // Both visible panes close. The hidden third pane is not selected.
  do {
    let a = try open("h")
    let b = try open("i")
    let c = try open("j")
    try session.splitTabs(first: a, second: b, stacked: false)
    try session.splitTabs(first: b, second: c, stacked: true)
    browser.refresh()
    browser.select(a)
    await browser.drain()
    precondition(browser.panes == [a, b])
    try session.closeTab(tab: a)
    try session.closeTab(tab: b)
    browser.refresh()
    precondition(browser.selected.isEmpty && browser.side.item(c) != nil)
    precondition(browser.pages[c] == nil)
  }

  // A live Essential moved to a different Space keeps its page and draft.
  do {
    let a = try open("map")
    let elsewhere = try session.createSpace(title: "Field notes")
    try session.relocate(item: a, placement: .essentials, anchor: "")
    browser.refresh()
    browser.choose(elsewhere)
    browser.select(a)
    let (page, driver) = load(a)
    await browser.drain()
    page.input()
    precondition(browser.side.spaceId == elsewhere && browser.active === page)
    try session.relocate(item: a, placement: .space, anchor: home)
    browser.refresh()
    precondition(browser.side.spaceId == home && browser.selected == a)
    precondition(browser.active === page && page.edited && !page.closed && !page.local)
    precondition(driver.requests == 0 && !driver.destroyed)
    await browser.drain()
    precondition(session.preferences().spaceId == home && session.preferences().selectedTab == a)

    let other = try open("itinerary")
    browser.refresh()
    browser.select(other)
    await browser.drain()
    try session.relocate(item: a, placement: .space, anchor: elsewhere)
    browser.refresh()
    precondition(browser.side.spaceId == home && browser.selected == other)
    precondition(browser.side.item(a) == nil)
  }

  // A full-screen page covers its neighbour. Closing it shows the start page.
  do {
    let a = try open("s")
    let b = try open("t")
    try session.splitTabs(first: a, second: b, stacked: false)
    browser.refresh()
    browser.select(a)
    let (_, player) = load(a)
    await browser.drain()
    player.fullScreen = true
    precondition(browser.panes == [a, b] && browser.fullScreenPage === browser.active)
    try session.closeTab(tab: a)
    browser.refresh()
    precondition(browser.selected.isEmpty && browser.pages[b] != nil)
  }

  // A local close also keeps the neighboring pane and its live page.
  do {
    let a = try open("k")
    let b = try open("l")
    try session.splitTabs(first: a, second: b, stacked: false)
    browser.refresh()
    browser.select(a)
    await browser.drain()
    precondition(browser.panes == [a, b])
    let kept = browser.pages[b]!
    browser.close(a)
    await browser.drain()
    precondition(browser.selected == b && browser.active === kept)
    precondition(session.preferences().selectedTab == b)
  }

  // a | (b / c) shows a and b. With the focus on b, a peer resizes and turns
  // the grid. Both panes stay, at the new revision.
  do {
    let a = try open("m")
    let b = try open("n")
    let c = try open("o")
    try session.splitTabs(first: a, second: b, stacked: false)
    try session.splitTabs(first: b, second: c, stacked: true)
    browser.refresh()
    browser.select(a)
    browser.select(b, keepingPair: true)
    let (left, leftView) = load(a)
    let (right, rightView) = load(b)
    await browser.drain()
    precondition(browser.panes == [a, b] && browser.selected == b)
    let stale = session.layout(tab: a)!
    try resize(0, to: 30, stacked: false)
    precondition(browser.panes == [a, b] && browser.selected == b)
    precondition(browser.layout?.revision == session.layout(tab: b)?.revision)
    precondition(browser.layout?.dividers.first?.firstPercent == 30)
    try resize(0, to: 30, stacked: true)
    precondition(browser.panes == [a, b] && browser.layout?.pair.vertical == true)
    try resize(1, to: 70, stacked: true)
    precondition(browser.panes == [a, b])
    precondition(browser.layout?.revision == session.layout(tab: b)?.revision)
    precondition(browser.pages[a] === left && browser.active === right)
    precondition(leftView.requests == 0 && rightView.requests == 0)

    let fresh = session.layout(tab: a)!
    precondition(fresh.gridId == stale.gridId && fresh.revision != stale.revision)
    browser.swapPane(stale, tab: a)
    await browser.drain()
    precondition(browser.message != nil && session.layout(tab: a)?.revision == fresh.revision)
    precondition(browser.panes == [a, b] && browser.selected == b)
    browser.message = nil

    browser.swapPane(fresh, tab: a)
    await browser.drain()
    precondition(browser.message == nil && browser.panes == [b, a] && browser.selected == b)
    precondition(browser.pages[a] === left && browser.active === right)
    // A selection in the sidebar asks for that tab's own pair.
    browser.select(a)
    precondition(browser.panes == [a, c])
    browser.select(b)
    browser.select(a, keepingPair: true)
    await browser.drain()
    precondition(browser.panes == [b, a] && browser.selected == a)
    // A restructure that ends the pair wins over the pair on screen.
    let grid = browser.layout!
    try session.detachPane(grid: grid.gridId, expected: grid.revision, tab: b)
    browser.refresh()
    precondition(browser.panes == [a, c] && browser.selected == a)
    precondition(browser.side.item(b) != nil)
  }

  // (a / b) | c shows a and c. The same holds with the focus on a.
  do {
    let a = try open("p")
    let b = try open("q")
    let c = try open("r")
    try session.splitTabs(first: a, second: c, stacked: false)
    try session.splitTabs(first: a, second: b, stacked: true)
    browser.refresh()
    browser.select(c)
    precondition(browser.panes == [a, c])
    browser.select(a, keepingPair: true)
    await browser.drain()
    try resize(0, to: 40, stacked: false)
    precondition(browser.panes == [a, c] && browser.selected == a)
    precondition(browser.layout?.revision == session.layout(tab: a)?.revision)
    try resize(0, to: 40, stacked: true)
    precondition(browser.panes == [a, c] && browser.layout?.pair.vertical == true)
    browser.select(a)
    precondition(browser.panes == [a, b])
  }
}

// The address editor stays open while a peer changes the tab it was opened for.
@MainActor
private func exerciseAddressTarget() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.openBrowser(directory: directory.path, storage: TestDeviceStorage())
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let home = browser.side.spaceId
  let next = "https://lake.test/next"
  browser.wide = true
  precondition(browser.addressPanel == .newTab(home))

  func load(_ id: String) -> (BrowserPage, TestDriver) {
    let page = browser.pages[id]!
    browser.commit(page, url: page.url, share: true)
    browser.finished(page, title: "Pane", success: true)
    return (page, mount(page, in: browser))
  }
  func edit() async throws -> (a: String, b: String) {
    let a = try session.openUrl(space: home, url: "https://lake.test/a").id
    let b = try session.openUrl(space: home, url: "https://lake.test/b").id
    try session.splitTabs(first: a, second: b, stacked: false)
    browser.refresh()
    browser.select(a)
    await browser.drain()
    precondition(browser.panes == [a, b] && browser.addressPanel == .location(a))
    browser.sheet = browser.addressPanel
    browser.message = nil
    return (a, b)
  }
  func openedFresh(besides tabs: [String]) {
    precondition(browser.row?.url == next && !tabs.contains(browser.selected))
    precondition(browser.side.spaceId == home && browser.sheet == nil)
  }

  // Focus moves to the neighbor, with or without a web view. It keeps its
  // address, page and draft. The entered address opens in a new tab.
  for mounted in [true, false] {
    let (a, b) = try await edit()
    let kept = browser.pages[b]!
    let view = mounted ? load(b).1 : nil
    await browser.drain()
    kept.input()
    try session.closeTab(tab: a)
    browser.refresh()
    precondition(browser.selected == b && browser.sheet == .location(a))
    browser.submit(next, in: a)
    await browser.drain()
    openedFresh(besides: [a, b])
    precondition(browser.pages[b] === kept && kept.edited && !kept.closed && !kept.local)
    precondition(session.currentVisit(tab: b)?.url == "https://lake.test/b")
    precondition(view?.requests ?? 0 == 0 && view?.destroyed != true && browser.message == nil)
  }

  // The peer's close is saved, but this window has not refreshed yet.
  do {
    let (a, b) = try await edit()
    let (page, view) = load(a)
    await browser.drain()
    try session.closeTab(tab: a)
    browser.submit(next, in: a)
    await browser.drain()
    openedFresh(besides: [a, b])
    precondition(view.requests == 0 && page.closed && browser.message == nil)
    precondition(session.currentVisit(tab: b)?.url == "https://lake.test/b")
  }

  // A draft in the original tab stays in Recovered on this device.
  do {
    let (a, b) = try await edit()
    let (draft, view) = load(a)
    await browser.drain()
    draft.input()
    try session.closeTab(tab: a)
    browser.refresh()
    precondition(browser.active === draft && draft.local && browser.addressPanel == .newTab(home))
    browser.submit(next, in: a)
    await browser.drain()
    openedFresh(besides: [a, b])
    precondition(draft.edited && !draft.closed && view.requests == 0 && !view.destroyed)
    precondition(browser.recovered.contains { browser.pages[$0] === draft })
  }

  // The original tab is still open. A web view loads the address in place.
  // Without one, the same tab gets a new page.
  for mounted in [true, false] {
    let (a, b) = try await edit()
    let old = browser.pages[a]!
    let view = mounted ? load(a).1 : nil
    await browser.drain()
    let count = browser.side.rows.count
    browser.submit(next, in: a)
    await browser.drain()
    precondition(browser.selected == a && browser.panes == [a, b] && browser.sheet == nil)
    precondition(browser.side.rows.count == count)
    if let view {
      precondition(view.requests == 1 && browser.active === old && !old.closed)
    } else {
      precondition(old.closed && browser.active !== old && browser.row?.url == next)
    }
    precondition(session.currentVisit(tab: b)?.url == "https://lake.test/b")
  }

  // A peer closes the tab after submission, before the queued save runs.
  // The editor keeps its input. A retry opens a new tab, not the neighbor.
  do {
    let (a, b) = try await edit()
    let kept = browser.pages[b]!
    kept.input()
    browser.submit(next, in: a)
    try session.closeTab(tab: a)
    await browser.drain()
    precondition(browser.sheet == .location(a) && browser.selected == b)
    precondition(browser.message == "This tab or split changed. Try again.")
    precondition(browser.pages[b] === kept && kept.edited && !kept.closed)
    precondition(session.currentVisit(tab: b)?.url == "https://lake.test/b")
    browser.message = nil
    browser.submit(next, in: a)
    await browser.drain()
    openedFresh(besides: [a, b])
    precondition(session.currentVisit(tab: b)?.url == "https://lake.test/b")
  }

  // A peer closes the tab before submission and removes its empty Space.
  // The failed save must not close the editor either.
  do {
    let work = try session.createSpace(title: "Work")
    let tab = try session.openUrl(space: work, url: "https://lake.test/work").id
    browser.refresh()
    browser.choose(work)
    browser.select(tab)
    await browser.drain()
    browser.sheet = browser.addressPanel
    browser.message = nil
    try session.closeTab(tab: tab)
    try session.removeSpace(space: work)
    let count = session.workspace(space: home).rows.count
    browser.submit(next, in: tab)
    await browser.drain()
    precondition(browser.message == "This Space is no longer available.")
    precondition(browser.sheet == .location(tab) && browser.side.spaceId == home)
    precondition(session.workspace(space: home).rows.count == count)
    browser.sheet = nil
    browser.message = nil
  }

  // Selecting the neighbor during the save keeps the focus there. The
  // submitted address still loads in its own pane.
  do {
    let (a, b) = try await edit()
    browser.submit(next, in: a)
    browser.submit("https://lake.test/duplicate", in: a)
    precondition(browser.sheet == .location(a))
    browser.select(b)
    await browser.drain()
    precondition(browser.selected == b && browser.panes == [a, b] && browser.sheet == nil)
    precondition(session.currentVisit(tab: a)?.url == next && browser.pages[a]?.url == next)
    precondition(session.currentVisit(tab: b)?.url == "https://lake.test/b")
  }

  // A panel opened during the save stays open with its own input.
  do {
    let (a, _) = try await edit()
    browser.submit(next, in: a)
    browser.sheet = browser.newTabPanel
    await browser.drain()
    precondition(browser.sheet == .newTab(home) && browser.selected == a)
    precondition(browser.active?.url == next && browser.message == nil)
  }

  // Reopening the same editor creates a different interaction, too.
  do {
    let (a, _) = try await edit()
    browser.submit(next, in: a)
    browser.sheet = nil
    browser.sheet = .location(a)
    await browser.drain()
    precondition(browser.sheet == .location(a) && browser.selected == a)
    precondition(browser.active?.url == next && browser.message == nil)
  }

  // Without a target, the address always opens in a new tab.
  let (a, b) = try await edit()
  browser.submit(next)
  await browser.drain()
  openedFresh(besides: [a, b])
  precondition(session.currentVisit(tab: a)?.url == "https://lake.test/a")
}

@MainActor
private func exerciseQueuedRename() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.openBrowser(directory: directory.path, storage: TestDeviceStorage())
  let space = session.sidebar().spaceId
  let tab = try session.openUrl(space: space, url: "https://lake.test/").id
  let neighbor = try session.openUrl(space: space, url: "https://ridge.test/").id
  let folder = try session.perform(action: .newFolder, selected: space, value: "Reports")
  try session.splitTabs(first: tab, second: neighbor, stacked: false)

  let browser = Browsing(session: session)
  defer { browser.dispose() }
  browser.wide = true
  for (target, kind) in [(tab, "tab"), (folder, "folder"), (space, "Space")] {
    let isSpace = target == space
    func submit(_ title: String) {
      if isSpace {
        browser.rename(space: true, target: target, title: title)
      } else {
        browser.edit(.rename, target, title)
      }
    }
    func name(in side: Sidebar) -> String? {
      isSpace ? side.spaceName : side.item(target)?.title
    }
    func changeName(_ title: String) throws {
      if isSpace {
        try session.renameSpace(space: target, title: title)
      } else {
        _ = try session.perform(action: .rename, selected: target, value: title)
      }
    }

    browser.select(tab)
    await browser.drain()
    precondition(browser.selected == tab && browser.panes == [tab, neighbor])
    let active = browser.active!
    let kept = browser.pages[neighbor]!

    // Both tickets are captured before the first one can save.
    submit("First local name")
    submit("Second local name")
    await browser.drain()
    precondition(
      name(in: session.workspace(space: space)) == "Second local name",
      "The second local \(kind) rename was lost")
    precondition(name(in: browser.side) == "Second local name" && browser.message == nil)
    precondition(browser.selected == tab && browser.active === active)

    // The writer's MainActor task can't start until this test suspends.
    submit("Queued name")
    try changeName("Peer name")
    browser.select(neighbor, keepingPair: true)
    await browser.drain()

    precondition(browser.selected == neighbor && browser.active === kept)
    precondition(browser.panes == [tab, neighbor])
    precondition(
      name(in: session.workspace(space: space)) == "Peer name",
      "The queued \(kind) rename overwrote the peer's name")
    precondition(name(in: browser.side) == "Peer name")
    precondition(browser.message == "The name changed. Review the current name and try again.")

    browser.message = nil
    submit("Retried name")
    await browser.drain()
    precondition(name(in: browser.side) == "Retried name" && browser.message == nil)

    browser.openRename(space: isSpace, target: target)
    guard case .rename(let editor) = browser.sheet else { fatalError("Missing \(kind) editor") }
    precondition(editor.title == "Retried name")
    try changeName("Changed while editing")
    browser.refresh()
    precondition(browser.sheet == .rename(editor))
    precondition(name(in: browser.side) == "Changed while editing")
    browser.submitRename(editor, title: "Stale editor name")
    precondition(browser.sheet == nil)
    await browser.drain()
    precondition(name(in: session.workspace(space: space)) == "Changed while editing")
    precondition(browser.message == "The name changed. Review the current name and try again.")

    browser.message = nil
    browser.openRename(space: isSpace, target: target)
    guard case .rename(let fresh) = browser.sheet else { fatalError("Missing fresh \(kind) editor") }
    precondition(fresh.title == "Changed while editing")
    browser.submitRename(editor, title: "Stale editor name")
    precondition(browser.sheet == .rename(fresh))
    browser.submitRename(fresh, title: "Fresh editor name")
    await browser.drain()
    precondition(name(in: session.workspace(space: space)) == "Fresh editor name")
    precondition(name(in: browser.side) == "Fresh editor name" && browser.message == nil)
  }

  let other = try session.createSpace(title: "Other")
  let otherTab = try session.openUrl(space: other, url: "https://pine.test/").id
  await browser.drain()
  browser.rename(space: true, target: space, title: "Original Space")
  browser.choose(other)
  browser.select(otherTab)
  let active = browser.active!
  await browser.drain()
  precondition(session.workspace(space: space).spaceName == "Original Space")
  precondition(browser.side.spaceId == other && browser.side.spaceName == "Other")
  precondition(browser.selected == otherTab && browser.active === active && browser.message == nil)
}

@MainActor
private func exerciseQueuedRelativeMove() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.openBrowser(directory: directory.path, storage: TestDeviceStorage())
  let space = session.sidebar().spaceId
  let first = try session.perform(action: .newFolder, selected: space, value: "Trail")
  let second = try session.perform(action: .newFolder, selected: space, value: "Maps")
  let tab = try session.openUrl(space: space, url: "https://lake.test/").id
  let other = try session.openUrl(space: space, url: "https://ridge.test/").id
  try session.relocate(item: tab, placement: .inside, anchor: first)

  let browser = Browsing(session: session)
  defer { browser.dispose() }
  browser.select(tab)
  await browser.drain()
  let draft = browser.active!
  draft.input()
  browser.mark(browser.side.item(other)!)

  let displayed = browser.side.item(tab)!
  precondition(displayed.parentId == first)
  browser.moveRelative(.outdent, displayed, in: space)
  try session.relocate(item: tab, placement: .inside, anchor: second)
  let changed = session.workspace(space: space).item(tab)!
  precondition(changed.parentId == second && changed.positionId != displayed.positionId)
  await browser.drain()

  precondition(browser.message != nil)
  precondition(session.workspace(space: space).item(tab)?.positionId == changed.positionId)
  let fresh = browser.side.item(tab)!
  precondition(fresh.parentId == second && fresh.positionId == changed.positionId)
  precondition(browser.selected == tab && browser.active === draft && draft.edited)
  precondition(browser.marked == [other])

  browser.message = nil
  browser.moveRelative(.outdent, fresh, in: space)
  await browser.drain()

  let moved = session.workspace(space: space).item(tab)!
  precondition(moved.parentId.isEmpty && moved.positionId != fresh.positionId)
  precondition(browser.message == nil && browser.side.item(tab)?.positionId == moved.positionId)
  precondition(browser.selected == tab && browser.active === draft && draft.edited)
  precondition(browser.marked == [other])
}

// A New tab editor keeps the Space it opened in. A peer can move the page
// behind it, and this window with it, to another Space.
@MainActor
private func exerciseNewTabSpace() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.openBrowser(directory: directory.path, storage: TestDeviceStorage())
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let home = browser.side.spaceId
  let next = "https://lake.test/next"

  // Opens the editor over a draft in Work. A peer then moves that tab Home.
  func edit() async throws -> (work: String, tab: String, draft: BrowserPage, view: TestDriver) {
    let work = try session.createSpace(title: "Work")
    let tab = try session.openUrl(space: work, url: "https://lake.test/a").id
    await browser.drain()
    browser.choose(work)
    browser.select(tab)
    let draft = browser.pages[tab]!
    browser.commit(draft, url: draft.url, share: true)
    browser.finished(draft, title: "Pane", success: true)
    let view = mount(draft, in: browser)
    await browser.drain()
    draft.input()
    browser.sheet = browser.newTabPanel
    browser.message = nil
    try session.relocate(item: tab, placement: .space, anchor: home)
    browser.refresh()
    await browser.drain()
    precondition(browser.side.spaceId == home && browser.selected == tab)
    precondition(browser.sheet == .newTab(work) && browser.newTabPanel == .newTab(home))
    return (work, tab, draft, view)
  }

  // The typed address opens in Work, and this window shows it there. The
  // moved tab stays in Home with its page and draft.
  do {
    let (work, tab, draft, view) = try await edit()
    browser.submit(next, space: work)
    browser.submit(next, space: work)
    await browser.drain()
    precondition(browser.sheet == nil)
    precondition(browser.side.spaceId == work && browser.row?.url == next)
    precondition(session.workspace(space: work).rows.map(\.url) == [next])
    precondition(session.workspace(space: home).rows.contains { $0.id == tab })
    precondition(browser.pages[tab] === draft && draft.edited && !draft.closed && !draft.local)
    precondition(view.requests == 0 && !view.destroyed && browser.message == nil)
    browser.choose(home)
    precondition(browser.selected == tab && browser.active === draft)
    await browser.drain()
  }

  // A peer removes Work once it is empty. Nothing opens in Home. The editor
  // stays open with its input even before this window knows Work is gone.
  for known in [true, false] {
    let (work, tab, draft, view) = try await edit()
    let rows = session.workspace(space: home).rows.count
    try session.removeSpace(space: work)
    if known { browser.refresh() }
    browser.submit(next, space: work)
    await browser.drain()
    precondition(browser.message == "This Space is no longer available.")
    precondition(browser.sheet == .newTab(work))
    precondition(browser.side.spaceId == home && browser.selected == tab)
    precondition(session.workspace(space: home).rows.count == rows)
    precondition(browser.active === draft && draft.edited && view.requests == 0)
    browser.sheet = nil
  }
}

@MainActor
private func exerciseCoveredPanes() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.openBrowser(directory: directory.path, storage: TestDeviceStorage())
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let home = browser.side.spaceId
  browser.wide = true

  func load(_ id: String) -> (BrowserPage, TestDriver) {
    let page = browser.pages[id]!
    browser.commit(page, url: page.url, share: true)
    browser.finished(page, title: "Video", success: true)
    return (page, mount(page, in: browser))
  }
  func receive(_ address: String) -> TestDriver {
    browser.incoming(address)
    return mount(browser.preview!, in: browser)
  }

  let first = try session.openUrl(space: home, url: "https://lake.test/first")
  let second = try session.openUrl(space: home, url: "https://lake.test/second")
  try session.splitTabs(first: first.id, second: second.id, stacked: false)
  browser.refresh()
  browser.select(first.id)
  let (left, leftVideo) = load(first.id)
  let (right, rightVideo) = load(second.id)
  await browser.drain()
  let split = [first.id, second.id]
  precondition(browser.panes == split && leftVideo.showing && rightVideo.showing)

  // A site in the other pane cannot start a modal request under the
  // native player. After it closes the same page can ask again.
  rightVideo.fullScreen = true
  precondition(browser.fullScreenPage === right)
  precondition(!browser.canAsk(left) && !browser.acceptsFile(from: left))
  precondition(browser.pageLink(from: left, url: "https://lake.test/next") == nil)
  rightVideo.fullScreen = false
  precondition(browser.canAsk(left) && browser.acceptsFile(from: left))
  precondition(browser.pageLink(from: left, url: "https://lake.test/next") != nil)

  // A remote rearrangement changes the layout of the same two views.
  let grid = browser.layout!
  let line = browser.visibleDivider!
  precondition(!line.vertical)
  try session.setDivider(
    grid: grid.gridId, expected: grid.revision, divider: line.id, percent: 35, stacked: true)
  browser.refresh()
  precondition(browser.visibleDivider?.firstPercent == 35 && browser.visibleDivider?.vertical == true)
  _ = try session.perform(action: .swap, selected: first.id, value: "")
  browser.refresh()
  precondition(browser.panes == [second.id, first.id])
  browser.wide = false
  precondition(browser.panes == [first.id] && browser.visibleDivider == nil)
  browser.wide = true
  _ = try session.perform(action: .swap, selected: first.id, value: "")
  browser.refresh()
  precondition(browser.panes == split && browser.visibleDivider?.firstPercent == 35)
  precondition(browser.pages[first.id] === left && browser.pages[second.id] === right)
  precondition(leftVideo.fullScreenExits == 0 && rightVideo.fullScreenExits == 0)

  // Keyboard shortcuts wait for the other pane’s player to close.
  rightVideo.fullScreen = true
  browser.shortcut { $0.sheet = .find }
  browser.shortcut { $0.sheet = $0.addressPanel }
  precondition(rightVideo.fullScreenExits == 1 && browser.sheet == nil)
  rightVideo.finishExit()
  precondition(browser.sheet == .find)
  browser.sheet = nil
  rightVideo.fullScreen = true
  browser.shortcut { $0.sheet = $0.addressPanel }
  browser.present(false)
  rightVideo.finishExit()
  precondition(browser.sheet == nil)
  browser.present(true)

  // A remount between resigning active and entering the background must
  // not restart a video, even if the device rotates in between.
  browser.present(false)
  browser.wide = false
  precondition(!mount(left, in: browser, foreground: false).showing)
  browser.wide = true
  precondition(!mount(right, in: browser, foreground: false).showing)
  browser.present(true)
  precondition(leftVideo.showing && rightVideo.showing)

  // Preview keeps both web views of the split, without media or full screen.
  var link = receive("https://incoming.test/")
  precondition(link.showing && !leftVideo.showing && !rightVideo.showing)
  precondition(browser.panes == split && !left.closed && !right.closed)
  precondition(browser.pages[first.id] === left && browser.pages[second.id] === right)

  // The scene can leave and return, or rotate, while Preview is open.
  browser.present(false)
  precondition(!link.showing && !leftVideo.showing && !rightVideo.showing)
  precondition(!mount(browser.preview!, in: browser, foreground: false).showing)
  browser.present(true)
  precondition(link.showing && !leftVideo.showing && !rightVideo.showing)
  browser.wide = false
  precondition(browser.panes == [first.id] && !mount(left, in: browser).showing)
  browser.wide = true
  precondition(!mount(left, in: browser).showing && !mount(right, in: browser).showing)

  // A second link replaces the first one. Dismissing it shows the split again.
  let replaced = link
  link = receive("https://incoming.test/next")
  precondition(replaced.destroyed && link.showing && !leftVideo.showing && !rightVideo.showing)
  browser.dismissPreview(foreground: true)
  precondition(browser.preview == nil && link.destroyed && browser.panes == split)
  precondition(leftVideo.showing && rightVideo.showing)
  precondition(browser.pages[first.id] === left && browser.pages[second.id] === right)
  precondition(leftVideo.requests == 0 && rightVideo.requests == 0)

  // The background closes Preview. Its panes wait for the scene.
  link = receive("https://incoming.test/")
  browser.closePreview()
  browser.present(false)
  precondition(link.destroyed && !leftVideo.showing && !rightVideo.showing)
  browser.present(true)
  precondition(leftVideo.showing && rightVideo.showing)

  // A remote close and a remote navigation arrive under Preview.
  link = receive("https://incoming.test/")
  left.input()
  try session.closeTab(tab: second.id)
  let visit = session.currentVisit(tab: first.id)!
  _ = try session.navigate(
    tab: visit.id, expected: visit.navigationId, url: "https://lake.test/next")
  browser.refresh()
  precondition(right.closed && rightVideo.destroyed && browser.panes == [first.id])
  precondition(left.local && left.edited && !left.closed && leftVideo.fullScreenExits == 1)
  let next = browser.active!
  precondition(next !== left && next.url == "https://lake.test/next")
  let nextVideo = mount(next, in: browser)
  precondition(link.showing && !nextVideo.showing && !leftVideo.showing)
  browser.dismissPreview(foreground: true)
  precondition(nextVideo.showing && !leftVideo.showing && !leftVideo.destroyed)
  precondition(browser.recovered.count == 1 && browser.pages[browser.recovered[0]] === left)
  precondition(leftVideo.requests == 0 && nextVideo.requests == 0)

  // A lock under Preview closes every page without waking a covered pane.
  browser.message = nil
  link = receive("https://incoming.test/")
  let shown = (nextVideo.shown, leftVideo.shown)
  browser.hide(confirmed: true)
  await browser.drain()
  precondition(browser.side.locked && browser.preview == nil && browser.pages.isEmpty)
  precondition(link.destroyed && nextVideo.destroyed && leftVideo.destroyed)
  browser.dismissPreview(foreground: true)
  browser.resume()
  await browser.drain()
  precondition(!browser.side.locked && shown == (nextVideo.shown, leftVideo.shown))
}

@MainActor
private func exerciseInactivePanes() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.openBrowser(directory: directory.path, storage: TestDeviceStorage())
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let home = browser.side.spaceId
  browser.wide = true

  func split(_ name: String) async throws -> [(page: BrowserPage, view: TestDriver)] {
    let first = try session.openUrl(space: home, url: "https://lake.test/\(name)/first").id
    let second = try session.openUrl(space: home, url: "https://lake.test/\(name)/second").id
    try session.splitTabs(first: first, second: second, stacked: false)
    browser.refresh()
    browser.select(first)
    let panes = [first, second].map { id -> (page: BrowserPage, view: TestDriver) in
      let page = browser.pages[id]!
      browser.commit(page, url: page.url, share: true)
      browser.finished(page, title: "Video", success: true)
      return (page: page, view: mount(page, in: browser))
    }
    await browser.drain()
    precondition(browser.panes == [first, second] && panes.allSatisfy { $0.view.showing })
    return panes
  }
  // Open Preview over the split, then let the scene resign active.
  func cover() -> (page: BrowserPage, view: TestDriver) {
    browser.incoming("https://incoming.test/")
    let page = browser.preview!
    let view = mount(page, in: browser)
    browser.commit(page, url: page.url, share: true)
    browser.finished(page, title: "Preview", success: true)
    precondition(view.showing)
    browser.present(false)
    precondition(!view.showing)
    return (page, view)
  }

  // Dismiss and Keep both leave the split asleep, also after a rotation.
  let pair = try await split("dismiss")
  let shown = pair.map { $0.view.shown }
  for (round, keep) in [false, true].enumerated() {
    let link = cover()
    browser.dismissPreview(keep: keep, foreground: false)
    precondition(browser.preview == nil && link.view.destroyed)
    precondition((browser.sheet == .keep) == keep && (browser.offered != nil) == keep)
    browser.wide = false
    precondition(!mount(pair[0].page, in: browser, foreground: false).showing)
    browser.wide = true
    for pane in pair {
      precondition(!mount(pane.page, in: browser, foreground: false).showing)
    }
    precondition(pair.map { $0.view.shown } == shown.map { $0 + round })
    browser.sheet = nil
    // The same views wake once when the scene is active again.
    browser.present(true)
    precondition(pair.allSatisfy { $0.view.showing && $0.view.requests == 0 })
    precondition(pair.map { $0.view.shown } == shown.map { $0 + round + 1 })
  }

  // A peer closes the selected pane under an inactive Preview. The pane that
  // takes the focus, or the recovered draft, waits for the scene as well.
  for draft in [false, true] {
    let panes = try await split(draft ? "draft" : "neighbor")
    let (first, second) = (panes[0], panes[1])
    if draft { first.page.input() }
    _ = cover()
    let before = panes.map { $0.view.shown }
    try session.closeTab(tab: first.page.tab)
    browser.refresh()
    let current = draft ? first : second
    precondition(browser.active === current.page && browser.panes == [browser.selected])
    precondition(first.page.local == draft && first.page.closed == !draft)
    precondition(!mount(current.page, in: browser, foreground: false).showing)
    browser.dismissPreview(foreground: false)
    precondition(!mount(current.page, in: browser, foreground: false).showing)
    precondition(panes.map { $0.view.shown } == before)
    browser.present(true)
    precondition(current.view.showing && current.view.requests == 0)
    precondition(!(draft ? second : first).view.showing)
    await browser.drain()
  }
}

@MainActor
private func exercisePageLinks() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let start = "https://lake.test/first"
  let target = "https://ridge.test/trail#route"
  browser.submit(start)
  await browser.drain()
  let page = browser.active!
  func offer() -> PageLink? { browser.pageLink(from: page, url: target) }
  precondition(offer() == nil)
  browser.commit(page, url: start, share: true)
  browser.finished(page, title: "First", success: true)
  await browser.drain()
  page.input()
  for denied in ["javascript:void(0)", "https://user@example.com/", "file:///local"] {
    precondition(browser.pageLink(from: page, url: denied) == nil)
  }
  let first = offer()!
  let copy = offer()!
  precondition(browser.copyAddress(first) == nil && browser.copyAddress(copy) == target)
  browser.follow(copy)

  let stale = offer()!
  browser.inPage(page, url: start + "#second", title: nil)
  browser.inPage(page, url: start, title: nil)
  await browser.drain()
  browser.follow(stale)
  let obscured = offer()!
  browser.reveal = true
  browser.reveal = false
  browser.follow(obscured)
  await browser.drain()
  precondition(browser.side.rows.count == 1 && browser.active === page)

  let background = offer()!
  browser.follow(background, background: true)
  browser.follow(background)
  await browser.drain()
  precondition(browser.active === page && page.edited && browser.pages.count == 1)
  precondition(browser.side.rows.map(\.url) == [start, target])
  let child = browser.side.rows.last!
  precondition(browser.pages[child.id] == nil)
  _ = try session.navigate(tab: child.id, expected: child.navigationId, url: target + "?from=peer")
  browser.refresh()
  precondition(browser.pages[child.id] == nil && browser.active === page)
  let next = "https://ridge.test/movie"
  let open = browser.pageLink(from: page, url: next, menu: false)!
  browser.follow(open)
  await browser.drain()
  precondition(browser.side.rows.map(\.url) == [start, next, target + "?from=peer"])
  precondition(browser.active?.url == next && browser.pages[child.id] == nil)
  precondition(offer() == nil)
  browser.select(page.tab)
  let changed = offer()!
  _ = try session.navigate(tab: changed.source, expected: changed.revision, url: next)
  precondition(browser.copyAddress(changed) == nil && offer() == nil)
  browser.refresh()
  precondition(browser.side.rows.count == 3)
}

@MainActor
private func exerciseSiteIcons() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: session)
  let url = "https://icons.test/lake"
  let pixels = Data(repeating: 100, count: 24 * 24 * 4)
  let encoded = pixels.base64EncodedString()
  browser.submit(url)
  await browser.drain()
  let page = browser.active!
  let icons = browser.icons
  precondition(icons.request(for: page, in: browser) == nil)
  browser.commit(page, url: url, share: false)
  browser.finished(page, title: "Posted", success: true)
  precondition(icons.request(for: page, in: browser) == nil)
  browser.commit(page, url: url, share: true)
  browser.finished(page, title: "Lake", success: true)
  let old = icons.request(for: page, in: browser)!
  browser.commit(page, url: url, share: true)
  browser.finished(page, title: "Lake", success: true)
  let next = icons.request(for: page, in: browser)!
  precondition(old != next)
  icons.receive(encoded, request: old, in: browser)
  icons.receive(String(encoded.dropLast()), request: next, in: browser)
  icons.receive(String(repeating: "$", count: 3072), request: next, in: browser)
  await browser.drain()
  precondition(session.savedIcons().isEmpty)
  icons.receive(encoded, request: next, in: browser)
  await browser.drain()
  let row = browser.row!
  precondition(icons.lookup(row)?.bgra == pixels && session.savedIcons().count == 1)
  browser.incoming("https://incoming.test/")
  let link = browser.preview!
  browser.commit(link, url: link.url, share: true)
  browser.finished(link, title: "Preview", success: true)
  precondition(icons.request(for: link, in: browser) == nil)
  browser.dismissPreview(foreground: true)
  browser.dispose()
  precondition(icons.lookup(row) == nil)
  let restored = Browsing(session: session)
  defer { restored.dispose() }
  await restored.icons.drain()
  precondition(restored.icons.lookup(row)?.bgra == pixels && restored.pages.isEmpty)
  restored.select(row.id)
  let live = restored.active!
  restored.commit(live, url: url, share: true)
  restored.finished(live, title: "Lake", success: true)
  let delayed = restored.icons.request(for: live, in: restored)!
  restored.clearHistory()
  restored.icons.receive(encoded, request: delayed, in: restored)
  await restored.drain()
  precondition(session.savedIcons().isEmpty && restored.icons.lookup(row) == nil)
  restored.settings { $0.rememberHistory = false }
  precondition(restored.icons.request(for: live, in: restored) == nil)
  restored.settings { $0.rememberHistory = true }
  await restored.drain()
  let active = restored.icons.request(for: live, in: restored)!
  let current = session.currentVisit(tab: row.id)!
  _ = try session.navigate(tab: row.id, expected: current.navigationId, url: "https://ridge.test/")
  restored.icons.receive(encoded, request: active, in: restored)
  await restored.drain()
  precondition(session.savedIcons().isEmpty && restored.icons.lookup(restored.row!) == nil)
}

@MainActor
private func exerciseHistoryReader() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let lake = "https://lake.test/shore"
  let trail = "https://trail.test/ridge"

  func visit(_ url: String, title: String) async {
    browser.submit(url)
    await browser.drain()
    guard let page = browser.active else { fatalError("Missing page") }
    browser.commit(page, url: url, share: true)
    browser.finished(page, title: title, success: true)
    await browser.drain()
  }

  func stored(_ query: String = "") -> [HistoryVisit] {
    session.historyPage(query: query, before: "", limit: 100).entries
  }

  await visit(lake, title: "Lake")
  await visit(trail, title: "Trail")
  await visit(lake, title: "Lake")
  let full = stored()
  precondition(full.filter { $0.url == lake }.count > 1 && full.contains { $0.url == trail })

  // History lists a repeat visit again. The Finder offers each address once.
  let reader = HistoryReader(page: 2)
  reader.show("", in: browser)
  precondition(reader.loading && reader.visits.isEmpty)
  await reader.drain()
  precondition(reader.visits == Array(full.prefix(2)) && reader.more)
  for _ in full where reader.more {
    reader.older(in: browser)
    reader.older(in: browser)
    await reader.drain()
  }
  precondition(reader.visits == full && !reader.more)
  let finder = HistoryReader()
  finder.suggest(" ", limit: 6, in: browser)
  await finder.drain()
  precondition(finder.suggestions.map(\.url) == [lake, trail])
  finder.suggest("RIDGE trail", limit: 6, in: browser)
  precondition(finder.suggestions.map(\.url) == [trail] && finder.loading)
  await finder.drain()
  precondition(finder.suggestions.map(\.url) == [trail])

  // Rows that no longer fit leave at once. Only the last query is answered.
  reader.show("lake", in: browser)
  precondition(!reader.visits.isEmpty && reader.visits.allSatisfy { $0.url == lake })
  precondition(reader.loading && !reader.more)
  reader.show("Trail  TEST", in: browser)
  precondition(reader.visits.isEmpty)
  await reader.drain()
  let found = stored("Trail  TEST")
  precondition(!found.isEmpty && found.allSatisfy { $0.url == trail })
  precondition(reader.visits == Array(found.prefix(2)))
  reader.show(" Trail  TEST ", in: browser)
  precondition(!reader.loading)

  // A new visit reloads an open list without losing the reader's place.
  reader.show("", in: browser)
  await reader.drain()
  reader.older(in: browser)
  await reader.drain()
  let reached = reader.visits.count
  precondition(reached > 2)
  await visit(trail, title: "Trail")
  let grown = stored()
  precondition(grown.count > full.count)
  reader.show("", in: browser)
  await reader.drain()
  precondition(reader.visits == Array(grown.prefix(reached)) && reader.more)

  // A reply that arrives after the list was cleared is dropped.
  reader.older(in: browser)
  reader.clear()
  await reader.drain()
  precondition(reader.visits.isEmpty && !reader.more && !reader.loading)
  reader.show("", in: browser)
  await reader.drain()
  precondition(!reader.visits.isEmpty)
  browser.clearHistory()
  await browser.drain()
  reader.show("", in: browser)
  await reader.drain()
  finder.suggest("", limit: 6, in: browser)
  await finder.drain()
  precondition(reader.visits.isEmpty && !reader.more && finder.suggestions.isEmpty)

  for clear in [false, true] {
    browser.submit(lake)
    await browser.drain()
    guard let page = browser.active else { fatalError("Missing page") }
    browser.commit(page, url: lake, share: true)
    if clear { browser.clearHistory() }
    browser.close(page.tab)
    await browser.drain()
    precondition(session.currentVisit(tab: page.tab) == nil)
    precondition(stored().map(\.url) == (clear ? [] : [lake]))
  }
}

@MainActor
private func exerciseInPageHistory() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let root = "https://lake.test/new"
  let next = "https://lake.test/notes?step=2"
  browser.submit(root)
  await browser.drain()
  let draft = browser.active!
  browser.inPage(draft, url: next, title: "Not committed")
  precondition(draft.url == root)
  browser.commit(draft, url: root, share: true)
  browser.finished(draft, title: "Editor", success: true)
  await browser.drain()
  draft.input()
  for url in [next, "\(next)#review", root, next] {
    browser.inPage(draft, url: url, title: "Notes")
    await browser.drain()
    precondition(draft.canReopen && draft.edited)
    precondition(browser.row?.url == url && browser.row?.title == "Notes")
    precondition(session.recent().first?.url == url)
  }
  browser.inPage(draft, url: "https://lake.test:8443/new", title: "Wrong origin")
  await browser.drain()
  precondition(browser.row?.url == next && draft.url == next)
  try session.closeTab(tab: draft.tab)
  browser.refresh()
  precondition(browser.recovered.count == 1 && draft.local && draft.edited)
  browser.inPage(draft, url: root, title: "Still local")
  await browser.drain()
  precondition(browser.side.rows.isEmpty && session.recent().first?.url == next)
  browser.submit(root)
  await browser.drain()
  let post = browser.active!
  browser.commit(post, url: root, share: false)
  browser.finished(post, title: "Posted", success: true)
  post.input()
  browser.inPage(post, url: next, title: "Private")
  await browser.drain()
  precondition(post.edited && !post.canReopen && post.url == next)
  precondition(browser.row?.url == root && browser.row?.title != "Private")
  precondition(session.recent().first?.title == "Notes")
}

@MainActor
private func exerciseRestoredDrafts() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let notice = "Your edits are in Recovered on this device."
  let form = "https://lake.test/form"
  let elsewhere = "https://lake.test/elsewhere"

  func open() async -> BrowserPage {
    browser.message = nil
    browser.submit(form)
    await browser.drain()
    return browser.active!
  }
  func commit(_ page: BrowserPage, _ address: String) {
    browser.commit(page, url: address, share: true)
    browser.finished(page, title: "Page", success: true)
  }
  // Type into the form, load another page, then go Back.
  func back(restored: Bool) async -> BrowserPage {
    let page = await open()
    commit(page, form)
    page.input()
    commit(page, elsewhere)
    await browser.drain()
    precondition(!page.edited)
    browser.commit(page, url: form, share: true)
    precondition(!page.edited)
    if restored { page.input() }
    browser.finished(page, title: "Form", success: true)
    await browser.drain()
    precondition(page.edited == restored && !page.local)
    return page
  }

  // A peer closes the tab.
  let closed = await back(restored: true)
  try session.closeTab(tab: closed.tab)
  browser.refresh()
  precondition(browser.active === closed && browser.message == notice)
  precondition(closed.local && closed.edited && !closed.closed)

  // A peer sends the tab to another address.
  let moved = await back(restored: true)
  let visit = session.currentVisit(tab: moved.tab)!
  _ = try session.navigate(
    tab: visit.id, expected: visit.navigationId, url: "https://lake.test/peer")
  browser.refresh()
  precondition(browser.active !== moved && browser.active?.url == "https://lake.test/peer")
  precondition(moved.local && moved.edited && !moved.closed && browser.message == notice)

  // A fresh load of the same address reports no draft, so none is kept.
  let fresh = await back(restored: false)
  try session.closeTab(tab: fresh.tab)
  browser.refresh()
  precondition(fresh.closed && browser.message == nil)

  // Input for a document that a queued commit has replaced stays behind.
  let replaced = await open()
  browser.commit(replaced, url: form, share: true)
  replaced.input()
  commit(replaced, elsewhere)
  await browser.drain()
  precondition(!replaced.edited)
  try session.closeTab(tab: replaced.tab)
  browser.refresh()
  precondition(replaced.closed && browser.message == nil)
}

@MainActor
private func exerciseProtectedWindow() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let ordinary = Browsing(session: root)
  let phrase = "cedar trees under the snow"
  guard let access = ordinary.access else { fatalError("Missing Space access") }
  access.start(title: "Private climbs")
  guard let request = access.prompt else { fatalError("Missing password prompt") }
  request.password = "short"
  await access.submit(request)
  precondition(request.error != nil && request.first == nil && request.password.isEmpty)
  request.password = phrase
  await access.submit(request)
  request.password = "mistyped password"
  await access.submit(request)
  precondition(request.error != nil && root.protectedSpaces().isEmpty)
  for _ in 1...2 {
    request.password = phrase
    await access.submit(request)
  }
  guard let entry = root.protectedSpaces().first else { fatalError("No protected Space") }
  precondition(request.password.isEmpty && request.first == nil && access.prompt == nil)
  precondition(entry.label == "Protected Space 1" && request.title.isEmpty)
  precondition(access.child?.side.spaceName == "Private climbs")

  func edit() async {
    guard let child = access.child else { fatalError("Missing private browser") }
    precondition(child.protectedSpace && child.access == nil && child.dataStore == nil)
    child.submit("https://winter.test/mountain")
    await child.drain()
    child.input()
    child.incoming("https://ordinary.test/")
    precondition(child.preview == nil && root.sidebar().rows.isEmpty)
    guard let page = child.active else { fatalError("Missing active protected page") }
    child.commit(page, url: page.url, share: true)
    child.finished(page, title: "Winter", success: true)
    await child.drain()
    precondition(child.pageLink(from: page, url: "https://ice.test/") == nil)
    let link = child.pageLink(from: page, url: "https://ice.test/", menu: false)!
    child.hide()
    child.follow(link)
    precondition(child.copyAddress(link) == nil)
    precondition(access.child == nil && page.closed && child.pages.isEmpty)
    precondition(!child.session.protectedInput() && child.side.locked)
    child.resume()
    await child.drain()
    precondition(child.side.locked)
  }
  await edit()
  access.start(entry)
  guard let retry = access.prompt else { fatalError("Missing second password prompt") }
  retry.password = "a different password"
  await access.submit(retry)
  precondition(retry.error != nil && access.child == nil)
  retry.password = phrase
  await access.submit(retry)
  access.poll()
  precondition(access.child?.side.rows.first?.host == "winter.test")
  precondition(access.child?.active == nil)
  ordinary.incoming("https://ordinary.test/")
  precondition(access.child == nil && ordinary.preview != nil)
  ordinary.dismissPreview(foreground: true)

  access.start(entry)
  guard let cancelled = access.prompt else { fatalError("Missing final prompt") }
  cancelled.password = phrase
  let work = Task { await access.submit(cancelled) }
  while cancelled.ticket == nil && access.child == nil && cancelled.error == nil {
    await Task.yield()
  }
  access.close()
  await work.value
  precondition(access.child == nil && access.prompt == nil && cancelled.password.isEmpty)
  ordinary.dispose()
}
/// Stops and reopens the app on one synthetic profile. A separate Space is
/// current at the stop. The ordinary window keeps its own Space and tab.
@MainActor
private struct ColdStart {
  struct Stay {
    let home: String
    let work: String
    let tab: String
    let other: String
    let space: String
    let note: String
  }
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  let phrase = "cedar trees under the snow"

  func remove() { try? FileManager.default.removeItem(at: directory) }

  // The profile stays locked until the previous launch releases its session.
  func connect() async throws -> Session {
    for _ in 1...500 {
      if let session = try? Session.open(directory: directory.path, profile: nil) {
        return session
      }
      try await Task.sleep(for: .milliseconds(10))
    }
    fatalError("The previous launch still holds this profile")
  }

  /// Reads a tab in Work, enters a separate Space and stops there. A peer's
  /// change arrives while that Space covers the ordinary window.
  func stop(
    protected: Bool = false, split: Bool = false, draft: Bool = false,
    change: @MainActor (Session, Stay) throws -> Void = { _, _ in },
    check: @MainActor (Browsing, Stay) -> Void = { _, _ in }
  ) async throws -> Stay {
    let root = try await connect()
    let ordinary = Browsing(session: root)
    let access = ordinary.access!
    let home = ordinary.side.spaceId
    let work = try root.createSpace(title: "Work")
    let tab = try root.openUrl(space: work, url: "https://lake.test/plan").id
    let other = try root.openUrl(space: work, url: "https://lake.test/map").id
    if split {
      try root.splitTabs(first: tab, second: other, stacked: false)
      ordinary.wide = true
    }
    ordinary.refresh()
    ordinary.choose(work)
    ordinary.select(tab)
    precondition(ordinary.panes == (split ? [tab, other] : [tab]))
    for id in ordinary.panes {
      let page = ordinary.pages[id]!
      ordinary.commit(page, url: page.url, share: true)
      ordinary.finished(page, title: "Lake", success: true)
    }
    await ordinary.drain()
    if draft { ordinary.active!.input() }

    if protected {
      access.start(title: "Diary")
      let request = access.prompt!
      for _ in 1...2 {
        request.password = phrase
        await access.submit(request)
      }
    } else {
      access.open(nil, title: "Journal", from: ordinary)
      await ordinary.drain()
    }
    guard let child = access.current, child !== ordinary else { fatalError("Missing Space") }
    precondition(child.protectedSpace == protected)
    child.submit("https://private.test/note")
    await child.drain()
    let stay = Stay(
      home: home, work: work, tab: tab, other: other, space: child.activeSpace,
      note: child.selected)
    precondition(!stay.note.isEmpty)
    // The separate Space saves its selection in its own profile.
    precondition(root.preferences().spaceId == work && root.preferences().selectedTab == tab)

    try change(root, stay)
    // The app refreshes both windows on each frame.
    access.poll()
    ordinary.refresh()
    await ordinary.drain()
    precondition(access.current === child && child.selected == stay.note)
    check(ordinary, stay)
    await child.icons.drain()
    await ordinary.icons.drain()
    ordinary.dispose()
    return stay
  }

  /// Syncs a change before the next launch creates its window.
  func edit(_ change: @MainActor (Session) throws -> Void) async throws {
    try change(try await connect())
  }

  /// A launch shows the ordinary window. It loads no page, asks for no
  /// password and keeps separate Spaces out of the switcher.
  func launch(_ stay: Stay, space: String, tab: String) async throws -> Browsing {
    let ordinary = Browsing(session: try await connect())
    let access = ordinary.access!
    precondition(access.current === ordinary && access.prompt == nil)
    precondition(ordinary.visibleSpaces.allSatisfy { $0.kind == .ordinary })
    precondition(!ordinary.visibleSpaces.contains { $0.id == stay.space })
    precondition(ordinary.side.spaceId == space && ordinary.selected == tab)
    precondition(ordinary.side.item(stay.note) == nil)
    precondition(ordinary.pages.isEmpty && ordinary.recovered.isEmpty && ordinary.message == nil)
    return ordinary
  }
}

@MainActor
private func exerciseRestoredEssential() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let home = browser.side.spaceId
  let work = try session.createSpace(title: "Work")
  let id = try session.openUrl(space: home, url: "https://lake.test/form").id
  try session.relocate(item: id, placement: .essentials, anchor: "")
  browser.refresh()
  browser.select(id)
  let page = browser.active!
  browser.choose(work)
  browser.select(id)
  browser.choose(home)
  precondition(browser.active === page)
  page.input()
  await browser.drain()
  try session.closeTab(tab: id)
  browser.refresh()
  precondition(browser.active === page && page.edited && !page.closed)
  precondition(browser.recovered(in: home) == [browser.selected])
  precondition(browser.recovered(in: work).isEmpty)
  browser.choose(work)
  precondition(browser.active == nil)
  browser.choose(home)
  precondition(browser.active === page)
}

@MainActor
private func exerciseColdStart() async throws {
  for protected in [false, true] {
    // Nothing changed. The last ordinary tab waits for a tap. The separate
    // Space still has its own tab once the user opens it again.
    do {
      let app = ColdStart()
      defer { app.remove() }
      let stay = try await app.stop(protected: protected)
      let ordinary = try await app.launch(stay, space: stay.work, tab: stay.tab)
      defer { ordinary.dispose() }
      let access = ordinary.access!
      if protected {
        access.start(ordinary.session.protectedSpaces().first { $0.id == stay.space }!)
        let request = access.prompt!
        request.password = app.phrase
        await access.submit(request)
      } else {
        access.open(stay.space, title: "", from: ordinary)
        await ordinary.drain()
      }
      let child = access.current!
      precondition(child !== ordinary && child.activeSpace == stay.space)
      precondition(child.selected == stay.note && child.pages.isEmpty)
      access.main(from: child)
      precondition(access.current === ordinary && ordinary.selected == stay.tab)
      ordinary.select(stay.tab)
      precondition(ordinary.active?.url == "https://lake.test/plan")
      await ordinary.drain()
    }

    // A peer moves the loaded tab behind the separate Space. The ordinary
    // window follows it, and so does the next launch.
    do {
      let app = ColdStart()
      defer { app.remove() }
      let stay = try await app.stop(
        protected: protected,
        change: { try $0.relocate(item: $1.tab, placement: .space, anchor: $1.home) },
        check: { ordinary, stay in
          precondition(ordinary.side.spaceId == stay.home && ordinary.selected == stay.tab)
          precondition(ordinary.active?.closed == false && ordinary.recovered.isEmpty)
        })
      let ordinary = try await app.launch(stay, space: stay.home, tab: stay.tab)
      ordinary.dispose()
    }

    // A peer closes it instead. The next launch shows the start page in Work.
    do {
      let app = ColdStart()
      defer { app.remove() }
      let stay = try await app.stop(
        protected: protected, change: { try $0.closeTab(tab: $1.tab) },
        check: { ordinary, stay in
          precondition(ordinary.side.spaceId == stay.work && ordinary.selected.isEmpty)
        })
      let ordinary = try await app.launch(stay, space: stay.work, tab: "")
      precondition(ordinary.side.item(stay.other) != nil)
      ordinary.dispose()
    }
  }

  // A draft in the closed tab is Recovered until the app stops.
  do {
    let app = ColdStart()
    defer { app.remove() }
    let stay = try await app.stop(
      draft: true, change: { try $0.closeTab(tab: $1.tab) },
      check: { ordinary, _ in
        precondition(ordinary.recovered == [ordinary.selected])
        precondition(ordinary.active?.edited == true && ordinary.active?.closed == false)
      })
    let ordinary = try await app.launch(stay, space: stay.work, tab: "")
    ordinary.dispose()
  }

  // On iPad the neighboring pane takes the focus and keeps it.
  do {
    let app = ColdStart()
    defer { app.remove() }
    let stay = try await app.stop(
      split: true, change: { try $0.closeTab(tab: $1.tab) },
      check: { ordinary, stay in precondition(ordinary.selected == stay.other) })
    let ordinary = try await app.launch(stay, space: stay.work, tab: stay.other)
    ordinary.wide = true
    precondition(ordinary.panes == [stay.other])
    ordinary.dispose()
  }

  // The change syncs while no window is showing the tab. A page that isn't
  // loaded doesn't take the user to another Space.
  do {
    let app = ColdStart()
    defer { app.remove() }
    let stay = try await app.stop()
    try await app.edit { try $0.relocate(item: stay.tab, placement: .space, anchor: stay.home) }
    let ordinary = try await app.launch(stay, space: stay.work, tab: "")
    ordinary.choose(stay.home)
    ordinary.select(stay.tab)
    precondition(ordinary.active?.url == "https://lake.test/plan")
    await ordinary.drain()
    ordinary.dispose()
  }

  // The tab and then its whole Space are gone. Fall back to the first Space.
  do {
    let app = ColdStart()
    defer { app.remove() }
    let stay = try await app.stop()
    try await app.edit { root in
      try root.closeTab(tab: stay.tab)
      try root.closeTab(tab: stay.other)
      try root.removeSpace(space: stay.work)
    }
    let ordinary = try await app.launch(stay, space: stay.home, tab: "")
    ordinary.dispose()
  }

  // The change arrives after launch, before the user opens the restored tab.
  for moved in [true, false] {
    let app = ColdStart()
    defer { app.remove() }
    let stay = try await app.stop()
    let ordinary = try await app.launch(stay, space: stay.work, tab: stay.tab)
    let root = ordinary.session
    if moved {
      try root.relocate(item: stay.tab, placement: .space, anchor: stay.home)
    } else {
      try root.closeTab(tab: stay.tab)
    }
    ordinary.refresh()
    await ordinary.drain()
    precondition(ordinary.side.spaceId == stay.work && ordinary.selected.isEmpty)
    precondition(ordinary.pages.isEmpty && ordinary.message == nil)
    ordinary.dispose()
  }

  // The restored split still shows its other pane, without loading it.
  do {
    let app = ColdStart()
    defer { app.remove() }
    let stay = try await app.stop(split: true)
    let ordinary = try await app.launch(stay, space: stay.work, tab: stay.tab)
    ordinary.wide = true
    precondition(ordinary.panes == [stay.tab, stay.other])
    try ordinary.session.closeTab(tab: stay.tab)
    ordinary.refresh()
    await ordinary.drain()
    precondition(ordinary.selected == stay.other && ordinary.panes == [stay.other])
    precondition(ordinary.pages.isEmpty)
    precondition(ordinary.session.preferences().selectedTab == stay.other)
    ordinary.dispose()
  }
}

@MainActor
private func exerciseZenPartitions() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let ordinary = Browsing(session: root)
  let source = directory.appendingPathComponent("zen-sessions.json")
  let bytes = Data(
    """
    {"spaces":[{"uuid":"s","name":"Travel"},{"uuid":"vault","name":"Itinerary","locked":true}],
      "tabs":[{"zenSyncId":"p","zenWorkspace":"s","userContextId":4,"entries":[{"url":"https://lake.test/"}]},
      {"zenSyncId":"a","zenWorkspace":"vault","entries":[{"url":"https://ridge.test/"}]}]}
    """.utf8)
  try bytes.write(to: source)
  guard let access = ordinary.access else { fatalError("Missing Space access") }
  defer { ordinary.dispose() }
  ordinary.reviewZen([source])
  await ordinary.drain()
  guard case .review(let report) = ordinary.transfer else { fatalError("Missing review") }
  precondition(report.sources.isEmpty && report.pins.isEmpty && report.tabs == 0)
  precondition(ordinary.zenFiles == [source])
  ordinary.protectZen()
  guard let canceled = access.prompt else { fatalError("Missing prompt") }
  precondition(canceled.snapshots == [source] && ordinary.zenFiles.isEmpty && ordinary.sheet == nil)
  access.close()
  precondition(canceled.snapshots.isEmpty)
  ordinary.reviewZen([source])
  await ordinary.drain()
  ordinary.protectZen()
  guard let request = access.prompt else { fatalError("Missing prompt") }
  let password = "the meadows above a still lake"
  for _ in 1...2 {
    request.password = password
    await access.submit(request)
  }
  guard let child = access.child else { fatalError("Missing protected review") }
  await child.drain()
  guard case .review(let locked) = child.transfer else { fatalError("Missing source list") }
  precondition(request.snapshots.isEmpty && child.zenFiles.isEmpty)
  precondition(!locked.canImport && locked.sources.count == 2)
  precondition(locked.sources[1].label == "Locked Space 1 · Itinerary")
  child.selectZenSource(1)
  child.selectZenSource(0)
  await child.drain()
  guard case .review(let selected) = child.transfer else { fatalError("Source unavailable") }
  precondition(selected.ticket != locked.ticket && selected.source == locked.sources[1].label)
  precondition(child.side.rows.isEmpty && ordinary.side.rows.isEmpty)
  child.importZen([])
  await child.drain()
  precondition(child.side.rows.filter { !$0.folder }.map { $0.url } == ["https://ridge.test/"])
  precondition(child.pages.isEmpty && root.sidebar().rows.isEmpty)
  child.showBeforeImport()
  await child.drain()
  guard case .previous(let saved) = child.transfer else { fatalError("Missing scoped backup") }
  precondition(saved.rows.isEmpty)
  access.close()
  precondition(child.transfer == nil && child.side.locked)
  access.open(nil, title: "Work", from: ordinary)
  await ordinary.drain()
  guard let work = access.isolated else { fatalError("Missing isolated window") }
  work.reviewZen([source])
  await work.drain()
  guard case .review(let choices) = work.transfer else { fatalError("Missing containers") }
  precondition(choices.sources.count == 1 && choices.sources[0].label == "Container 4")
  work.selectZenSource(0)
  work.sheet = nil
  await work.drain()
  precondition(work.transfer == nil && work.side.rows.isEmpty)
  work.reviewZen([source])
  await work.drain()
  work.selectZenSource(0)
  await work.drain()
  work.importZen([])
  await work.drain()
  precondition(work.side.rows.filter { !$0.folder }.map { $0.url } == ["https://lake.test/"])
  precondition(work.pages.isEmpty)
  let copy = try root.beforeImport(space: "")
  let after = try Data(contentsOf: source)
  precondition(after == bytes && copy == nil && root.sidebar().rows.isEmpty)
}

@MainActor
private func exerciseZenOpenTabs() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let ordinary = Browsing(session: root)
  guard let access = ordinary.access else { fatalError("Missing Space access") }
  defer { ordinary.dispose() }
  // The session file is picked later, from a different folder.
  let elsewhere = directory.appendingPathComponent("backups")
  try FileManager.default.createDirectory(at: elsewhere, withIntermediateDirectories: true)
  let side = directory.appendingPathComponent("zen-sessions.json")
  let extra = elsewhere.appendingPathComponent("sessionstore.json")
  let spaces = #"[{"uuid":"s","name":"Travel"},{"uuid":"vault","name":"Itinerary","locked":true}]"#
  func sidebar(_ more: String = "") -> Data {
    Data(
      """
      {"lastCollected":1730010000111,"spaces":\(spaces),
       "tabs":[{"zenSyncId":"p","zenWorkspace":"s","pinned":true,"entries":[{"url":"https://lake.test/next"}],
         "_zenPinnedInitialState":{"entry":{"url":"https://lake.test/"}}},
         {"zenSyncId":"b","zenWorkspace":"vault","entries":[{"url":"https://ridge.test/"}]}\(more)]}
      """.utf8)
  }
  func sessionFile(_ more: String = "") -> Data {
    Data(
      """
      {"session":{"lastUpdate":1729000000000},"windows":[{"spaces":\(spaces),
       "tabs":[{"zenSyncId":"new","zenWorkspace":"s","entries":[{"url":"https://valley.test/"}]},
         {"zenSyncId":"work","zenWorkspace":"s","userContextId":4,"entries":[{"url":"https://work.test/"}]},
         {"zenSyncId":"kept","zenWorkspace":"vault","entries":[{"url":"https://harbor.test/"}]}\(more)]}]}
      """.utf8)
  }
  try sidebar().write(to: side)
  try sessionFile().write(to: extra)
  func shown(_ browser: Browsing) -> ZenReport {
    guard case .review(let report) = browser.transfer else { fatalError("Missing Zen review") }
    return report
  }

  let mixed = elsewhere.appendingPathComponent("mixed.json")
  try sidebar(
    """
    ,{"zenSyncId":"other","zenWorkspace":"s","pinned":true,"entries":[{"url":"https://valley.test/post"}],
      "_zenPinnedInitialState":{"entry":{"url":"https://valley.test/"}}},
     {"zenSyncId":"tile","zenEssential":true,"entries":[{"url":"https://harbor.test/post"}],
      "_zenPinnedInitialState":{"entry":{"url":"https://harbor.test/"}}}
    """
  ).write(to: mixed)
  ordinary.reviewZen([mixed])
  await ordinary.drain()
  let report = shown(ordinary)
  let chosen = report.ordinaryPins
  let ids = report.currentAddresses(chosen)
  precondition(ids.count == 2 && report.pins.count == 3)
  var changed = report
  changed.pins[0].currentUrl = "https://lake.test/another"
  precondition(changed.currentAddresses(chosen) == [report.pins[1].tab])
  precondition(report.pins.filter { ids.contains($0.tab) }.map(\.currentUrl) == [
    "https://lake.test/next", "https://valley.test/post",
  ])

  ordinary.reviewZen([side, extra, side])
  guard case .problem = ordinary.transfer else { fatalError("Three files accepted") }
  ordinary.reviewZen([extra])
  await ordinary.drain()
  guard case .problem(let alone) = ordinary.transfer else { fatalError("Session file accepted") }
  precondition(alone.contains("zen-sessions.jsonlz4") && ordinary.zenFiles.isEmpty)

  ordinary.reviewZen([side])
  await ordinary.drain()
  let first = shown(ordinary)
  precondition(first.canImport && first.onlyPins && first.openTabs == nil)
  precondition(first.tabs == 1 && first.pins.count == 1 && ordinary.zenFiles == [side])
  // A picker error, the wrong file and an unreadable file leave the review
  // on screen, and the session still accepts it.
  ordinary.addZenTabs(.failure(CocoaError(.fileReadNoPermission)), for: shown(ordinary).ticket)
  precondition(ordinary.zenProblem != nil && ordinary.zenAdding == nil)
  for wrong in [side, elsewhere.appendingPathComponent("missing")] {
    ordinary.addZenTabs(.success(wrong), for: shown(ordinary).ticket)
    precondition(ordinary.zenAdding != nil && ordinary.zenProblem == nil)
    precondition(shown(ordinary).ticket == first.ticket)
    ordinary.importZen([])
    ordinary.protectZen()
    precondition(ordinary.sheet == .importZen && access.prompt == nil)
    await ordinary.drain()
    precondition(ordinary.zenProblem != nil && ordinary.zenAdding == nil)
    precondition(shown(ordinary).ticket == first.ticket && ordinary.zenFiles == [side])
  }
  ordinary.importZen([first.pins[0].tab])
  await ordinary.drain()
  precondition(ordinary.side.rows.map { $0.url } == ["https://lake.test/next"])

  // A review with nothing new is not kept by the session. A failed attempt
  // leaves it on screen, and it can still gain a session file.
  ordinary.reviewZen([side])
  await ordinary.drain()
  let done = shown(ordinary)
  precondition(!done.canImport && done.openTabs == nil && ordinary.zenFiles == [side])
  // A result from the original picker must not attach to this new review.
  ordinary.addZenTabs(.success(extra), for: first.ticket)
  await ordinary.drain()
  precondition(ordinary.zenAdding == nil && ordinary.zenProblem == nil)
  precondition(shown(ordinary).ticket == done.ticket && ordinary.zenFiles == [side])
  ordinary.addZenTabs(.success(side), for: shown(ordinary).ticket)
  await ordinary.drain()
  precondition(ordinary.zenProblem != nil && shown(ordinary).ticket == done.ticket)
  ordinary.addZenTabs(.success(extra), for: shown(ordinary).ticket)
  await ordinary.drain()
  let added = shown(ordinary)
  precondition(added.canImport && added.tabs == 1 && added.openTabs == 1 && !added.onlyPins)
  precondition(ordinary.zenProblem == nil && ordinary.zenFiles == [side, extra])
  ordinary.sheet = nil

  // Closing the panel during the read drops both reviews.
  try sidebar(
    #","#
      + #"{"zenSyncId":"late","zenWorkspace":"s","pinned":true,"entries":[{"url":"https://meadow.test/next"}],"#
      + #""_zenPinnedInitialState":{"entry":{"url":"https://meadow.test/"}}}"#
  ).write(to: side)
  ordinary.reviewZen([side])
  await ordinary.drain()
  let closed = shown(ordinary)
  ordinary.addZenTabs(.success(extra), for: shown(ordinary).ticket)
  ordinary.sheet = nil
  await ordinary.drain()
  precondition(ordinary.transfer == nil && ordinary.zenAdding == nil && ordinary.zenFiles.isEmpty)
  do {
    _ = try root.confirmZen(ticket: closed.ticket, useCurrent: [])
    fatalError("A cancelled review was accepted.")
  } catch let error as LabError { precondition(error.userMessage.contains("Review")) }
  precondition(ordinary.side.rows.count == 1)

  // The first review stays up during the read. Its pins are still there
  // for the choices made before the second file was added.
  ordinary.reviewZen([side])
  await ordinary.drain()
  let before = shown(ordinary)
  precondition(before.canImport && before.pins.count == 1 && before.tabs == 1)
  ordinary.addZenTabs(.success(extra), for: shown(ordinary).ticket)
  precondition(shown(ordinary).ticket == before.ticket)
  await ordinary.drain()
  let both = shown(ordinary)
  precondition(both.ticket != before.ticket && both.canImport && ordinary.zenProblem == nil)
  precondition(both.tabs == 2 && both.openTabs == 1 && both.openCollectedMs == 1_729_000_000_000)
  precondition(
    both.collectedMs == 1_730_010_000_111 && both.pins.map(\.tab) == before.pins.map(\.tab))
  precondition(ordinary.zenFiles == [side, extra] && ordinary.side.rows.count == 1)
  ordinary.addZenTabs(.success(extra), for: shown(ordinary).ticket)
  precondition(ordinary.zenAdding == nil)
  do {
    _ = try root.confirmZen(ticket: before.ticket, useCurrent: [])
    fatalError("A replaced review was accepted.")
  } catch let error as LabError { precondition(error.userMessage.contains("Review")) }
  precondition(shown(ordinary).ticket == both.ticket)

  // Both references cross the password prompt and are read inside the grant.
  ordinary.protectZen()
  guard let canceled = access.prompt else { fatalError("Missing prompt") }
  precondition(canceled.snapshots == [side, extra] && ordinary.zenFiles.isEmpty)
  access.close()
  precondition(canceled.snapshots.isEmpty && ordinary.transfer == nil)
  ordinary.reviewZen([extra, side])
  await ordinary.drain()
  precondition(shown(ordinary).openTabs == 1 && ordinary.zenFiles == [extra, side])
  ordinary.protectZen()
  guard let request = access.prompt else { fatalError("Missing prompt") }
  try sessionFile(
    #","# + #"{"zenSyncId":"pier","zenWorkspace":"vault","entries":[{"url":"https://pier.test/"}]}"#
  ).write(to: extra)
  let password = "a quiet harbor before the rain"
  for _ in 1...2 {
    request.password = password
    await access.submit(request)
  }
  guard let child = access.child else { fatalError("Missing protected review") }
  await child.drain()
  let locked = shown(child)
  precondition(request.snapshots.isEmpty && child.zenFiles.isEmpty && locked.openTabs == nil)
  precondition(locked.sources.map(\.label) == ["Container 4", "Locked Space 1 · Itinerary"])
  // A protected Space has no file of its own to pair and opens no picker.
  child.addZenTabs(.success(extra), for: shown(child).ticket)
  precondition(child.zenAdding == nil && child.zenProblem == nil)
  child.selectZenSource(1)
  await child.drain()
  let vault = shown(child)
  precondition(vault.tabs == 3 && vault.openTabs == 2 && vault.openCollectedMs == 1_729_000_000_000)
  child.importZen([])
  await child.drain()
  precondition(
    child.side.rows.filter { !$0.folder }.map { $0.url }
      == ["https://ridge.test/", "https://harbor.test/", "https://pier.test/"])
  access.close()
  precondition(child.side.locked && child.transfer == nil)
  precondition(ordinary.side.rows.map { $0.url } == ["https://lake.test/next"])

  // Selecting both files at once works in either order. A repeat shows
  // that the session file was read and had nothing new.
  ordinary.reviewZen([extra, side])
  await ordinary.drain()
  ordinary.importZen([before.pins[0].tab])
  await ordinary.drain()
  precondition(
    ordinary.side.rows.map { $0.url }
      == ["https://lake.test/next", "https://meadow.test/next", "https://valley.test/"])
  ordinary.reviewZen([side, extra])
  await ordinary.drain()
  let again = shown(ordinary)
  precondition(!again.canImport && again.openTabs == 0 && again.openCollectedMs != nil)
  precondition(ordinary.zenFiles.count == 2)
  ordinary.sheet = nil

  // An isolated Space lists a container that only the session file has.
  // Leaving the Space during the read ends the review.
  access.open(nil, title: "Work", from: ordinary)
  await ordinary.drain()
  guard let work = access.isolated else { fatalError("Missing isolated window") }
  work.reviewZen([side])
  await work.drain()
  let empty = shown(work)
  precondition(empty.sources.isEmpty && !empty.canImport && work.zenFiles == [side])
  work.addZenTabs(.success(extra), for: shown(work).ticket)
  work.hide()
  await work.drain()
  precondition(access.isolated == nil && work.transfer == nil && work.zenAdding == nil)
  access.open(work.isolatedID, title: "", from: ordinary)
  precondition(access.isolated === work)
  work.reviewZen([side])
  await work.drain()
  work.addZenTabs(.success(extra), for: shown(work).ticket)
  await work.drain()
  let choices = shown(work)
  precondition(choices.sources.map(\.label) == ["Container 4"] && choices.openTabs == nil)
  precondition(work.zenFiles == [side, extra])
  work.selectZenSource(0)
  await work.drain()
  let container = shown(work)
  precondition(container.tabs == 1 && container.openTabs == 1 && work.zenFiles.count == 2)
  work.importZen([])
  await work.drain()
  precondition(work.side.rows.filter { !$0.folder }.map { $0.url } == ["https://work.test/"])
  let kept = try (Data(contentsOf: side), Data(contentsOf: extra))
  precondition(kept.0.count > sidebar().count && kept.1.count > sessionFile().count)
}

/// Uses a real local profile, but the test decides when the other one opens.
private final class SlowSession: Session, @unchecked Sendable {
  private let lock = NSLock()
  private let gate = DispatchSemaphore(value: 0)
  private var running = false
  private var next: Session?

  var started: Bool { lock.withLock { running } }

  func finish(_ session: Session?) {
    lock.withLock { next = session }
    gate.signal()
  }

  func wait() throws -> Session {
    lock.withLock { running = true }
    gate.wait()
    guard let session = lock.withLock({ next }) else { throw LabError.LinkOffline(message: "") }
    return session
  }

  override func switchProfile() throws -> Session { try wait() }

  override func changeLink(id: String, command: LinkCommand, value: String) throws -> Session? {
    try wait()
  }
}

/// Address arrival during each way to replace a profile. The address opens
/// once, in whichever profile remains.
@MainActor
private func exerciseArrivals() async throws {
  enum Route: CaseIterable { case load, change, link }

  func until(_ ready: () -> Bool) async throws {
    for _ in 0..<2000 {
      if ready() { return }
      try await Task.sleep(for: .milliseconds(5))
    }
    fatalError("Timed out while changing profiles")
  }

  for route in Route.allCases {
    for succeeds in [true, false] {
      let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent(UUID().uuidString)
      defer { try? FileManager.default.removeItem(at: directory) }
      try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
      func open(_ name: String) throws -> Session {
        try Session.openBrowser(
          directory: directory.appendingPathComponent(name).path, storage: TestDeviceStorage())
      }
      let source = SlowSession(unsafeFromHandle: try open("first").uniffiCloneHandle())
      let other = try open("second")
      let profile = AppleProfile { file, _ in
        if file == nil { return source }
        return try source.wait()
      }

      // A cold start holds its link until the first window exists.
      profile.load()
      profile.preview(URL(string: "https://shown.test/")!)
      precondition(profile.browser == nil)
      try await until { !profile.busy }
      profile.openIncoming()
      let old = profile.browser!
      let shown = old.preview!
      precondition(shown.url == "https://shown.test/")
      old.commit(shown, url: "https://shown.test/receipt", share: false)
      old.dismissPreview(foreground: true)

      old.sheet = .sync
      let setup = DeviceSetup(session: source)
      var work: Task<Void, Never>?
      switch route {
      case .load: profile.load(directory)
      case .change: work = Task { await old.changeProfile { profile.install($0) } }
      case .link:
        work = Task {
          let problem = await setup.advance(
            "code", in: old, active: { true }, connected: { profile.install($0) })
          precondition(problem == nil)
        }
      }
      try await until { source.started }
      profile.preview(URL(string: "https://arrival.test/form?step=1")!)
      profile.openIncoming()
      precondition(profile.browser === old && old.preview == nil)
      precondition(old.sheet == (route == .load ? nil : .sync))
      if succeeds {
        // Leaving the app closes the sheet, but the change continues.
        old.sheet = nil
        profile.openIncoming()
        precondition(old.preview == nil)
      }
      source.finish(succeeds ? other : nil)
      await work?.value
      try await until { !profile.busy }

      let winner = profile.browser!
      precondition(succeeds ? winner.session === other : winner === old)
      if route == .link && !succeeds {
        // The sheet still shows the error. The link follows once it closes.
        precondition(setup.failure != nil && old.sheet == .sync)
        profile.openIncoming()
        precondition(old.preview == nil)
        old.sheet = nil
      }
      profile.openIncoming()
      let page = winner.preview!
      precondition(page.url == "https://arrival.test/form?step=1" && !page.closed)
      precondition(winner.sheet == nil && winner.offered == nil && shown.closed)
      profile.openIncoming()
      precondition(winner.preview === page)
      winner.dismissPreview(foreground: true)
      profile.openIncoming()
      precondition(winner.preview == nil)
      precondition(source.sidebar().rows.isEmpty && other.sidebar().rows.isEmpty)

      // The visible Space has its own Sync sheet.
      if route == .load && succeeds {
        let access = winner.access!
        access.open(nil, title: "Trails", from: winner)
        await winner.drain()
        let trails = access.isolated!
        trails.sheet = .sync
        profile.preview(URL(string: "https://arrival.test/isolated")!)
        profile.openIncoming()
        precondition(trails.sheet == .sync && trails.preview == nil && winner.preview == nil)
        trails.sheet = nil
        profile.openIncoming()
        precondition(trails.preview?.url == "https://arrival.test/isolated" && winner.preview == nil)
        access.lock(trails)
      }

      // An address that did open stays behind with its window.
      if !succeeds {
        profile.preview(URL(string: "https://opened.test/")!)
        precondition(winner.preview == nil)
        profile.openIncoming()
        let opened = winner.preview!
        profile.install(other)
        profile.openIncoming()
        precondition(opened.closed && profile.browser !== winner)
        precondition(profile.browser!.preview == nil && profile.browser!.offered == nil)
      }
      profile.browser?.dispose()
    }
  }
}

@MainActor
private func exerciseKeptLinks() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let ordinary = Browsing(session: root)
  let access = ordinary.access!
  let home = ordinary.side.spaceId
  ordinary.submit("https://lake.test")
  await ordinary.drain()
  let draft = ordinary.active!
  draft.input()

  func offer(_ caller: Browsing, _ address: String) -> IncomingLink {
    caller.incoming(address)
    let preview = caller.preview!
    caller.commit(preview, url: address, share: true)
    caller.finished(preview, title: "Preview", success: true)
    caller.dismissPreview(keep: true, foreground: true)
    precondition(preview.closed && caller.sheet == .keep)
    return caller.offered!
  }

  func makeOffice() throws -> String {
    let child = try root.createIsolated(title: "Office")
    return try child.perform(action: .newFolder, selected: child.sidebar().spaceId, value: "Plans")
  }

  let plans = try makeOffice()
  let id = root.isolatedSpaces().first!.id
  let early = offer(ordinary, "https://docs.test/first")
  await early.isolated(id)
  let stale = early.chosen!
  let office = stale.browser!
  precondition(office.active == nil && office.pages.isEmpty && access.isolated == nil)
  precondition(ordinary.active === draft && draft.edited)
  ordinary.sheet = nil
  early.keep(stale, folder: plans)
  await office.drain()
  precondition(ordinary.offered == nil && office.side.rows.count == 1 && access.isolated == nil)

  let keep = offer(ordinary, "https://docs.test/report")
  await keep.isolated(id)
  precondition(keep.chosen?.browser === office)
  keep.keep(stale, folder: plans)
  precondition(keep.failed && ordinary.sheet == .keep)
  keep.keep(keep.chosen!, folder: plans)
  await office.drain()
  precondition(access.isolated === office && ordinary.active === draft)
  precondition(office.row?.parentId == plans && office.row?.url == "https://docs.test/report")
  precondition(office.active != nil && office.dataStore != ordinary.dataStore)
  precondition(root.findTabs(space: "", query: "docs.test", limit: 5).isEmpty)
  precondition(root.recent().isEmpty)

  let phrase = "cedar trees under the snow"
  func newFolder() throws -> String {
    let child = try root.createProtected(ticket: root.beginProtected(), password: phrase)
    defer { try? child.lock() }
    return try child.perform(
      action: .newFolder, selected: child.sidebar().spaceId, value: "Private")
  }
  let folder = try newFolder()
  let locked = root.protectedSpaces().first!.id
  let link = "https://private.test/report"
  offer(office, link).unlock(locked)
  let canceled = access.prompt!
  precondition(office.offered == nil && canceled.link?.url == link && access.child == nil)
  access.close()
  precondition(access.isolated === office && canceled.link == nil)
  offer(office, link).unlock(locked)
  let request = access.prompt!
  request.password = "another phrase"
  await access.submit(request)
  precondition(access.child == nil && request.error != nil)
  request.password = phrase
  await access.submit(request)
  func dismissUnlocked() -> (IncomingLink, IncomingLink.Destination) {
    let first = access.child!
    let review = first.offered!
    let destination = review.chosen!
    precondition(request.link == nil && first.side.rows.count == 1 && first.pages.isEmpty)
    precondition(destination.name == "Protected Space 1" && review.directory == nil)
    review.reset()
    review.ordinary(home)
    precondition(review.chosen === destination)
    access.close()
    review.keep(destination, folder: folder)
    precondition(first.side.locked && first.offered == nil && access.isolated === office)
    return (review, destination)
  }
  let (oldReview, oldPlace) = dismissUnlocked()
  precondition(oldPlace.browser == nil)
  offer(office, link).unlock(locked)
  let next = access.prompt!
  next.password = phrase
  await access.submit(next)
  guard let second = access.child else { fatalError(next.error ?? "Missing unlocked window") }
  oldReview.keep(oldPlace, folder: folder)
  await second.drain()
  precondition(second.side.rows.count == 1 && second.pages.isEmpty)
  let secret = second.offered!
  secret.keep(secret.chosen!, folder: folder)
  await second.drain()
  precondition(second.row?.url == link && second.row?.parentId == folder)
  precondition(second.dataStore == nil && second.active != nil && second.offered == nil)
  access.close()
  precondition(root.findTabs(space: "", query: "private.test", limit: 5).isEmpty)
  precondition(office.session.findTabs(space: "", query: "private.test", limit: 5).isEmpty)
  let back = offer(office, "https://public.test/news")
  back.ordinary(home)
  back.keep(back.chosen!, folder: "")
  await ordinary.drain()
  precondition(access.isolated == nil && !draft.closed && draft.edited)
  precondition(ordinary.row?.url == "https://public.test/news")
  precondition(office.side.rows.count == 2)
  ordinary.dispose()
}

@MainActor
private func exerciseIsolatedWindow() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let ordinary = Browsing(session: root)
  let home = ordinary.dataStore
  guard let access = ordinary.access else { fatalError("Missing partition directory") }
  ordinary.submit("https://lake.test")
  await ordinary.drain()
  guard let draft = ordinary.active else { fatalError("No ordinary tab") }
  precondition(!ordinary.hasLocalEdits)
  draft.input()
  precondition(ordinary.hasLocalEdits && !access.hasParkedEdits)

  access.open(nil, title: "Office", from: ordinary)
  await ordinary.drain()
  guard let entry = root.isolatedSpaces().first else { fatalError("No isolated Space") }
  let key = access.isolated?.dataStore
  precondition(key != nil && home != nil && key != home && key != UUID(uuidString: entry.id))
  let local = try root.mobileSiteId()
  precondition(home == UUID(uuidString: local))
  func switchAway() async throws {
    guard let work = access.isolated else { fatalError("Missing separate window") }
    precondition(work.access == nil && !work.protectedSpace && work.dataStore == key)
    precondition(work.side.rows.isEmpty && work.active == nil)
    work.submit("https://notes.test")
    await work.drain()
    guard let page = work.active else { fatalError("Missing draft") }
    work.commit(page, url: page.url, share: true)
    work.finished(page, title: "Test", success: true)
    await work.drain()
    precondition(page.canReopen && CapturePage(page, in: work) == nil)
    page.input()
    work.hide()
    precondition(access.isolated == nil && ordinary.active === draft && draft.edited)
    precondition(access.hasParkedEdits)
    try work.session.closeTab(tab: page.tab)
    access.trim()
    access.open(entry.id, title: "", from: ordinary)
    precondition(access.isolated === work && !page.closed)
    precondition(work.active === page && page.local && work.side.rows.isEmpty)
    work.incoming("https://arrival.test")
    precondition(work.preview != nil && ordinary.preview == nil)
    work.dismissPreview(foreground: true)
    work.hide()
    precondition(!page.closed && access.isolated == nil)
    ordinary.hide()
    await ordinary.drain()
    precondition(!page.closed && !draft.closed && !ordinary.side.locked)
    ordinary.hide(confirmed: true)
    await ordinary.drain()
    precondition(page.closed && draft.closed && ordinary.side.locked)
    precondition(root.isolatedSpaces().isEmpty)
  }
  try await switchAway()
  ordinary.resume()
  await ordinary.drain()
  access.open(entry.id, title: "", from: ordinary)
  await ordinary.drain()
  precondition(access.isolated?.dataStore == key && access.isolated?.active == nil)
  precondition(ordinary.side.rows.count == 1 && ordinary.dataStore == home)
  ordinary.dispose()
}
@MainActor
private func exerciseSiteReset() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let ordinary = Browsing(session: root)
  let main = ordinary.dataStore!
  let other = try root.createSpace(title: "Evening")
  ordinary.refresh()
  ordinary.choose(other)
  ordinary.submit("https://lake.test")
  await ordinary.drain()
  let draft = ordinary.active!
  draft.input()
  precondition(ordinary.dataStore == main)
  guard let access = ordinary.access else { fatalError("Missing partition directory") }
  access.open(nil, title: "Journal", from: ordinary)
  await ordinary.drain()
  let work = access.isolated!
  let original = work.dataStore!
  work.submit("https://journal.test")
  await work.drain()
  let note = work.active!
  note.input()
  ordinary.chooseSiteInterval(7)
  work.chooseSiteInterval(1)
  await ordinary.drain()
  await work.drain()
  precondition(ordinary.siteDays == 7 && work.siteDays == 1)
  precondition(
    !note.closed && !draft.closed && original == work.dataStore && ordinary.dataStore == main)
  work.resetSites()
  await work.drain()
  precondition(note.closed && work.pages.isEmpty && work.side.rows.count == 1)
  precondition(!draft.closed && ordinary.dataStore == main)
  precondition(work.dataStore != original && work.dataStore != main && work.siteDays == 1)
  work.chooseSiteInterval(0)
  await work.drain()
  precondition(work.siteDays == 0 && ordinary.siteDays == 7)
  await work.clearRetiredSites { old in
    precondition(old == original)
    throw CocoaError(.fileWriteUnknown)
  }
  var removed = [UUID]()
  await work.clearRetiredSites { removed.append($0) }
  await work.clearRetiredSites { removed.append($0) }
  await ordinary.clearRetiredSites { removed.append($0) }
  precondition(removed == [original])
  work.hide()
  ordinary.resetSites()
  await ordinary.drain()
  await ordinary.clearRetiredSites { removed.append($0) }
  precondition(removed == [original, main] && draft.closed && ordinary.dataStore != main)
  ordinary.dispose()
}

@MainActor
private func exerciseProtectedSiteStorage() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let ordinary = Browsing(session: root)
  let main = ordinary.dataStore!
  let password = "Private site storage test phrase"
  let id: String
  let saved: UUID
  let fresh: UUID
  do {
    let first = Browsing(
      session: try root.createProtected(ticket: root.beginProtected(), password: password))
    id = first.session.partitionId()!
    precondition(first.dataStore == nil)
    first.submit("https://lake.test")
    await first.drain()
    let initial = first.active!
    first.keepSitesAfterLock(true)
    await first.drain()
    saved = first.dataStore!
    first.chooseSiteInterval(30)
    await first.drain()
    precondition(first.siteDays == 30)
    precondition(initial.closed && first.pages.isEmpty && saved != main)
    // Lock before the queued icon read gets a turn on the main actor.
    first.icons.restore(in: first)
    first.dispose()
  }
  func reopen() throws -> Browsing {
    try Browsing(
      session: root.openProtected(ticket: root.beginProtected(), space: id, password: password))
  }
  let reader = HistoryReader()
  do {
    let next = try reopen()
    precondition(next.dataStore == saved && next.siteDays == 30)
    next.resetSites()
    await next.drain()
    fresh = next.dataStore!
    precondition(fresh != saved && fresh != main)
    next.keepSitesAfterLock(false)
    await next.drain()
    precondition(next.dataStore == nil && next.siteDays == 0)
    // A dismissed search must not keep the previous window's lease alive.
    reader.show("", in: next)
    reader.suggest("lake", limit: 6, in: next)
    reader.clear()
    next.dispose()
  }
  let clean = try reopen()
  precondition(reader.visits.isEmpty && reader.suggestions.isEmpty)
  var retired = [UUID]()
  await clean.clearRetiredSites { retired.append($0) }
  await clean.clearRetiredSites { retired.append($0) }
  precondition(retired == [saved, fresh] && clean.dataStore == nil && clean.siteDays == 0)
  ordinary.keepSitesAfterLock(false)
  await ordinary.drain()
  precondition(ordinary.dataStore == main && ordinary.side.rows.isEmpty)
  clean.dispose()

  guard let access = ordinary.access else { fatalError("Missing Space access") }
  access.start(title: "Campsites")
  let draft = access.prompt!
  draft.password = password
  await access.submit(draft)
  precondition(!draft.rememberSites)
  draft.rememberSites = true
  draft.password = "a different password"
  await access.submit(draft)
  precondition(!draft.rememberSites && draft.error != nil)
  draft.password = password
  await access.submit(draft)
  draft.rememberSites = true
  draft.password = password
  await access.submit(draft)
  let newStore = access.child!.dataStore!
  precondition(!draft.rememberSites && newStore != main && newStore != saved && newStore != fresh)
  let newID = access.child!.session.partitionId()!
  access.close()
  let entry = root.protectedSpaces().first { $0.id == newID }!
  access.start(entry)
  let reopenRequest = access.prompt!
  precondition(!reopenRequest.rememberSites)
  reopenRequest.password = password
  await access.submit(reopenRequest)
  precondition(access.child?.dataStore == newStore)
  ordinary.dispose()
}

@MainActor
private func exerciseSpaceRow() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let ordinary = Browsing(session: root)
  let second = try root.createSpace(title: "Travel")
  ordinary.refresh()
  guard let access = ordinary.access else { fatalError("Missing Space access") }
  let first = ordinary.activeSpace
  ordinary.submit("https://lake.test")
  await ordinary.drain()
  let draft = ordinary.active!
  draft.input()
  access.open(nil, title: "Journal", from: ordinary)
  await ordinary.drain()
  guard let journal = access.isolated else { fatalError("Missing journal") }
  let id = journal.activeSpace
  journal.submit("https://journal.test")
  await journal.drain()
  let note = journal.active!
  note.input()
  journal.reveal = true
  journal.chooseVisible(second)
  precondition(access.current === ordinary && ordinary.reveal && ordinary.activeSpace == second)
  access.start(title: "Woody")
  guard let prompt = access.prompt else { fatalError("Missing prompt") }
  for _ in 1...2 {
    prompt.password = "river walk on a sunny day"
    await access.submit(prompt)
  }
  guard let secret = access.child else { fatalError("Missing protected view") }
  let privateID = secret.activeSpace
  precondition(secret.visibleSpaces.map(\.id) == [first, second, id, privateID])
  precondition(secret.visibleSpaces.last?.label == "Protected Space 1")
  secret.submit("https://private.test")
  await secret.drain()
  let privatePage = secret.active!
  secret.chooseVisible(id)
  precondition(access.current === journal && journal.active === note)
  secret.chooseVisible(first)
  precondition(access.current === journal)
  journal.chooseVisible(privateID)
  precondition(access.current === secret && secret.active === privatePage)
  secret.chooseVisible(first)
  precondition(access.current === ordinary && ordinary.active === draft)
  access.close()
  precondition(secret.side.locked && privatePage.closed && !note.closed && !draft.closed)
  precondition(ordinary.visibleSpaces.map(\.id) == [first, second, id])
  ordinary.chooseVisible(privateID)
  precondition(access.current === ordinary)
  ordinary.chooseVisible(id)
  access.lock(journal)
  precondition(access.current === ordinary && note.closed && !draft.closed)
  precondition(ordinary.visibleSpaces.map(\.id) == [first, second])
  ordinary.dispose()
}

@MainActor
private func exerciseLongSpaceRow() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let ordinary = Browsing(session: root)
  defer { ordinary.dispose() }
  guard let access = ordinary.access else { fatalError("Missing Space access") }
  let home = ordinary.activeSpace
  var order = [home]
  for number in 2...12 { order.append(try root.createSpace(title: "Trail \(number)")) }
  ordinary.refresh()
  let edge = order[11]
  ordinary.chooseVisible(edge)
  ordinary.submit("https://lake.test")
  await ordinary.drain()
  let draft = ordinary.active!
  draft.input()

  func openIsolated(_ title: String) async -> (Browsing, BrowserPage) {
    access.open(nil, title: title, from: ordinary)
    await ordinary.drain()
    guard let window = access.isolated else { fatalError("Missing isolated window") }
    window.submit("https://notes.test")
    await window.drain()
    let page = window.active!
    page.input()
    return (window, page)
  }
  let (journal, note) = await openIsolated("Journal")
  journal.chooseVisible(edge)
  let (office, report) = await openIsolated("Office")
  order += [journal.activeSpace, office.activeSpace]
  precondition(office.visibleSpaces.map(\.id) == order)
  precondition(office.visibleSpaces.prefix(12).allSatisfy { $0.kind == .ordinary })
  precondition(office.visibleSpaces.suffix(2).allSatisfy { $0.kind == .isolated })

  // Cross from the last ordinary Space to each isolated Space and back.
  office.chooseVisible(journal.activeSpace)
  precondition(access.current === journal && journal.active === note)
  journal.chooseVisible(edge)
  precondition(access.current === ordinary && ordinary.activeSpace == edge)
  precondition(ordinary.active === draft)
  ordinary.chooseVisible(office.activeSpace)
  precondition(access.current === office && office.active === report)

  // Locking the last Space returns to the tab last used in the root window.
  let locked = order.removeLast()
  access.lock(office)
  precondition(access.current === ordinary && access.isolated == nil)
  precondition(ordinary.activeSpace == edge && ordinary.active === draft)
  precondition(report.closed && !note.closed && !draft.closed)
  precondition(ordinary.visibleSpaces.map(\.id) == order)
  ordinary.chooseVisible(locked)
  precondition(access.current === ordinary && ordinary.activeSpace == edge)
  ordinary.chooseVisible(order.last!)
  precondition(access.current === journal && journal.active === note)
  precondition(journal.visibleSpaces.map(\.id) == order)
  journal.chooseVisible(home)
  precondition(access.current === ordinary && ordinary.activeSpace == home)
  precondition(ordinary.active == nil && !draft.closed)
}

@MainActor
private func exerciseSpaceKeys() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let ordinary = Browsing(session: root)
  defer { ordinary.dispose() }
  guard let access = ordinary.access else { fatalError("Missing Space access") }
  let home = ordinary.activeSpace
  ordinary.stepSpace()
  precondition(access.current === ordinary && ordinary.activeSpace == home)

  let trail = try root.createSpace(title: "Trail")
  // This Space exists on the device but has never been opened in the window.
  let archive = try root.createIsolated(title: "Archive")
  ordinary.refresh()
  ordinary.chooseVisible(trail)
  ordinary.submit("https://lake.test")
  await ordinary.drain()
  let draft = ordinary.active!
  draft.input()
  access.open(nil, title: "Journal", from: ordinary)
  await ordinary.drain()
  guard let journal = access.isolated else { fatalError("Missing isolated window") }
  journal.submit("https://notes.test")
  await journal.drain()
  let note = journal.active!
  note.input()
  precondition(journal.visibleSpaces.map(\.id) == [home, trail, journal.activeSpace])
  precondition(!journal.visibleSpaces.contains { $0.id == archive.isolatedId() })

  // Go around the strip in both directions without closing either draft.
  journal.stepSpace()
  precondition(access.current === ordinary && ordinary.activeSpace == home)
  ordinary.stepSpace()
  precondition(ordinary.activeSpace == trail && ordinary.active === draft)
  ordinary.stepSpace()
  precondition(access.current === journal && journal.active === note)
  journal.stepSpace(back: true)
  precondition(access.current === ordinary && ordinary.activeSpace == trail)
  ordinary.stepSpace(back: true)
  precondition(ordinary.activeSpace == home)
  ordinary.stepSpace(back: true)
  precondition(access.current === journal && !note.closed && !draft.closed)

  // A window behind the current one cannot switch, and an editor keeps its Space.
  ordinary.stepSpace()
  precondition(access.current === journal && ordinary.activeSpace == home)
  journal.openRename(space: true, target: journal.side.spaceId)
  guard case .rename(let rename) = journal.sheet else { fatalError("Missing Space editor") }
  journal.stepSpace()
  precondition(access.current === journal && journal.sheet == .rename(rename))
  journal.sheet = nil
  journal.message = "Read this first."
  journal.stepSpace()
  precondition(access.current === journal)
  journal.message = nil
  journal.stepSpace(back: true)
  precondition(ordinary.activeSpace == trail)
  ordinary.sheet = ordinary.addressPanel
  ordinary.stepSpace()
  precondition(access.current === ordinary && ordinary.sheet == .location(draft.tab))
  ordinary.sheet = nil
  ordinary.incoming("https://incoming.test")
  ordinary.stepSpace()
  precondition(access.current === ordinary && ordinary.preview != nil)
  ordinary.dismissPreview(foreground: true)

  // Wait for the player. Leaving the app cancels the switch.
  let video = mount(draft, in: ordinary)
  video.fullScreen = true
  ordinary.stepSpace(back: true)
  ordinary.present(false)
  video.finishExit()
  precondition(ordinary.activeSpace == trail)
  ordinary.present(true)

  // The next Space locks before the player closes. Go to the one after it.
  video.fullScreen = true
  ordinary.stepSpace()
  precondition(ordinary.activeSpace == trail && video.fullScreenExits == 2)
  access.lock(journal)
  video.finishExit()
  precondition(access.current === ordinary && ordinary.activeSpace == home)
  precondition(note.closed && !draft.closed)
  journal.stepSpace()
  ordinary.stepSpace(back: true)
  precondition(access.isolated == nil && ordinary.activeSpace == trail)

  // The password prompt blocks the shortcut. Leaving the app removes the
  // protected Space from the strip, so cycling cannot reopen it or ask again.
  access.start(title: "Diary")
  guard let request = access.prompt else { fatalError("Missing password prompt") }
  ordinary.stepSpace()
  precondition(access.prompt === request && ordinary.activeSpace == trail)
  for _ in 1...2 {
    request.password = "cedar trees under the snow"
    await access.submit(request)
  }
  guard let diary = access.child else { fatalError("Missing protected window") }
  diary.stepSpace()
  precondition(access.current === ordinary && ordinary.activeSpace == home)
  ordinary.stepSpace(back: true)
  precondition(access.current === diary)
  access.close()
  precondition(access.current === ordinary && diary.side.locked)
  diary.stepSpace()
  ordinary.stepSpace(back: true)
  precondition(ordinary.activeSpace == trail)
  ordinary.stepSpace()
  precondition(ordinary.activeSpace == home && access.child == nil && access.prompt == nil)
}

@MainActor
private func exerciseLockRequest() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let ordinary = Browsing(session: root)
  defer { ordinary.dispose() }
  guard let access = ordinary.access else { fatalError("Missing Space access") }

  func load(_ url: String, in window: Browsing) async -> BrowserPage {
    window.submit(url)
    await window.drain()
    guard let page = window.active else { fatalError("Missing page") }
    window.commit(page, url: page.url, share: true)
    window.finished(page, title: "Notes", success: true)
    await window.drain()
    return page
  }

  let draft = await load("https://lake.test", in: ordinary)
  draft.input()
  ordinary.requestLock()
  precondition(ordinary.sheet == nil && !draft.closed && !ordinary.side.locked)

  // Without local edits, Lock Space takes effect at once. An edit in
  // another Space does not count.
  let id: String
  do {
    access.open(nil, title: "Journal", from: ordinary)
    await ordinary.drain()
    guard let first = access.isolated else { fatalError("Missing isolated window") }
    id = first.activeSpace
    let saved = await load("https://journal.test", in: first)
    precondition(!first.hasLocalEdits && ordinary.hasLocalEdits)
    first.requestLock()
    precondition(first.sheet == nil && saved.closed && access.current === ordinary)
  }

  access.open(id, title: "", from: ordinary)
  await ordinary.drain()
  guard let journal = access.isolated else { fatalError("Missing reopened window") }
  let note = await load("https://journal.test/draft", in: journal)
  note.input()
  journal.requestLock()
  precondition(journal.sheet == .confirmLock && access.current === journal && !note.closed)
  journal.sheet = nil
  journal.confirmLock()
  precondition(access.current === journal && journal.active === note && note.edited)

  // A peer closes the tab. Its draft still needs a confirmation while
  // another tab is selected.
  try journal.session.closeTab(tab: note.tab)
  journal.refresh()
  precondition(journal.recovered.count == 1 && note.local && !note.closed)
  journal.message = nil
  let other = await load("https://journal.test/other", in: journal)
  precondition(!other.edited && journal.active === other)
  journal.requestLock()
  precondition(journal.sheet == .confirmLock && !note.closed && !other.closed)
  journal.confirmLock()
  precondition(journal.sheet == nil && note.closed && other.closed)
  precondition(access.current === ordinary && !draft.closed && draft.edited)
  precondition(!ordinary.visibleSpaces.contains { $0.id == id })

  // An open confirmation never holds up an automatic lock.
  let phrase = "cedar trees under the snow"
  do {
    access.start(title: "Diary")
    guard let setup = access.prompt else { fatalError("Missing password prompt") }
    for _ in 1...2 {
      setup.password = phrase
      await access.submit(setup)
    }
    guard let diary = access.child else { fatalError("Missing protected window") }
    let entry = await load("https://diary.test", in: diary)
    entry.input()
    diary.requestLock()
    access.poll()
    precondition(diary.sheet == .confirmLock && access.child === diary && !entry.closed)
    access.close()
    precondition(diary.sheet == nil && diary.side.locked && entry.closed && access.child == nil)
    diary.confirmLock()
    diary.requestLock()
    precondition(diary.sheet == nil && access.current === ordinary)
  }

  access.start(root.protectedSpaces().first!)
  guard let unlock = access.prompt else { fatalError("Missing unlock prompt") }
  unlock.password = phrase
  await access.submit(unlock)
  guard let again = access.child else { fatalError(unlock.error ?? "Missing unlocked window") }
  let last = await load("https://diary.test/later", in: again)
  last.input()
  again.requestLock()
  precondition(again.sheet == .confirmLock)
  try again.session.lock()
  access.poll()
  precondition(again.sheet == nil && last.closed && access.child == nil)
  precondition(access.current === ordinary && !draft.closed && draft.edited)
}

/// Saves a command for real, then holds its result until the test lets go.
private final class HeldSession: Session, @unchecked Sendable {
  private final class HeldRename: RenameTicket, @unchecked Sendable {
    private var session: HeldSession?

    convenience init(_ ticket: RenameTicket, session: HeldSession) {
      self.init(unsafeFromHandle: ticket.uniffiCloneHandle())
      self.session = session
    }

    override func save(title: String) throws {
      guard let session else { preconditionFailure() }
      session.begin()
      try super.save(title: title)
      session.hold(())
    }
  }

  private let state = NSLock()
  private let gate = DispatchSemaphore(value: 0)
  private var armed = false
  private var held = false
  private var count = 0

  var saved: Bool { state.withLock { held } }
  var calls: Int { state.withLock { count } }

  func arm() {
    state.withLock {
      armed = true
      count = 0
    }
  }

  func release() { gate.signal() }

  private func hold<T>(_ value: T) -> T {
    let wait = state.withLock {
      if armed { held = true }
      return armed
    }
    if wait { gate.wait() }
    return value
  }

  private func begin() { state.withLock { count += 1 } }

  override func perform(action: Action, selected: String, value: String) throws -> String {
    begin()
    return hold(try super.perform(action: action, selected: selected, value: value))
  }

  override func beginRename(space: Bool, target: String) throws -> RenameTicket {
    HeldRename(try super.beginRename(space: space, target: target), session: self)
  }

  override func openUrl(space: String, url: String) throws -> Visit {
    begin()
    return hold(try super.openUrl(space: space, url: url))
  }

  override func confirmAddressMove(request: AddressMove) throws -> Visit {
    begin()
    return hold(try super.confirmAddressMove(request: request))
  }
}

private final class HeldRoot: Session, @unchecked Sendable {
  override func createNamedProtected(ticket: String, title: String, password: String) throws
    -> Session
  {
    let child = try super.createNamedProtected(ticket: ticket, title: title, password: password)
    return HeldSession(unsafeFromHandle: child.uniffiCloneHandle())
  }

  override func openProtected(ticket: String, space: String, password: String) throws -> Session {
    let child = try super.openProtected(ticket: ticket, space: space, password: password)
    return HeldSession(unsafeFromHandle: child.uniffiCloneHandle())
  }
}

/// A protected Space locks after a command is saved but before its result
/// reaches the window. The result and any queued command must go nowhere.
@MainActor
private func exerciseLateWrites() async throws {
  enum Route: CaseIterable { case rename, open, move }

  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = HeldRoot(
    unsafeFromHandle: try Session.open(directory: directory.path, profile: nil).uniffiCloneHandle())
  let ordinary = Browsing(session: root)
  defer { ordinary.dispose() }
  guard let access = ordinary.access else { fatalError("Missing Space access") }
  ordinary.submit("https://lake.test/draft")
  await ordinary.drain()
  guard let draft = ordinary.active else { fatalError("Missing ordinary page") }
  draft.input()
  let home = ordinary.side.spaceId
  let selected = ordinary.selected
  let phrase = "cedar trees under the snow"
  let moved = "https://ridge.test/route"

  // The core refuses a new unlock while an old command still holds the Space.
  func unlock() async throws -> Browsing {
    access.start(root.protectedSpaces().first!)
    guard let request = access.prompt else { fatalError("Missing unlock prompt") }
    for _ in 0..<20 {
      request.password = phrase
      await access.submit(request)
      if let child = access.child { return child }
      try await Task.sleep(for: .milliseconds(50))
    }
    fatalError(request.error ?? "Missing unlocked window")
  }

  func checkOrdinary() {
    precondition(access.current === ordinary && access.child == nil && access.prompt == nil)
    precondition(ordinary.selected == selected && ordinary.active === draft)
    precondition(!draft.closed && draft.edited && ordinary.pages.count == 1)
    precondition(ordinary.side.spaceId == home && !ordinary.side.locked)
    precondition(ordinary.sheet == nil && ordinary.message == nil)
  }

  func checkLocked(_ window: Browsing) {
    precondition(window.side.locked && window.side.rows.isEmpty && window.pages.isEmpty)
    precondition(window.selected.isEmpty && window.layout == nil && window.pendingMoves.isEmpty)
    precondition(window.sheet == nil && window.message == nil)
  }

  // Returning releases the old window, so the next unlock can succeed.
  func interrupt(_ route: Route) async throws {
    let window = try await unlock()
    guard let held = window.session as? HeldSession else { fatalError("Missing held session") }
    let tab = window.side.rows.first { !$0.folder && $0.url != moved }!
    var review: AddressMove?
    if route == .move {
      let source = window.side.rows.first { $0.url == moved }!
      openMove(source.id, in: window)
      window.reviewAddress(source.id, to: home)
      await window.drain()
      guard case .confirmMove(let request) = window.sheet else { fatalError("Missing review") }
      review = request
    } else {
      window.select(tab.id)
      await window.drain()
    }

    held.arm()
    switch route {
    case .rename: window.edit(.rename, tab.id, "Private ridge")
    case .open: window.submit(moved)
    case .move: window.confirmAddress(review!)
    }
    window.edit(.newFolder, window.side.spaceId, "Queued")
    for _ in 0..<2000 where !held.saved { try await Task.sleep(for: .milliseconds(5)) }
    precondition(held.saved)

    if route == .open {
      // The idle timer closes the session before the next poll sees it.
      try window.session.lock()
      access.poll()
    } else {
      access.close()
    }
    checkLocked(window)
    checkOrdinary()

    held.release()
    try await Task.sleep(for: .milliseconds(100))
    precondition(held.calls == 1)
    checkLocked(window)
    ordinary.refresh()
    checkOrdinary()
  }

  func create() async {
    access.start(title: "Diary")
    guard let setup = access.prompt else { fatalError("Missing password prompt") }
    for _ in 1...2 {
      setup.password = phrase
      await access.submit(setup)
    }
    guard let window = access.child else { fatalError("Missing protected window") }
    window.submit("https://diary.test/")
    await window.drain()
    access.close()
  }
  await create()

  for route in Route.allCases { try await interrupt(route) }
  checkOrdinary()
  precondition(ordinary.side.rows.map(\.url).sorted() == ["https://lake.test/draft", moved])

  // Each saved command survives once. Work still queued at the lock does not run.
  let window = try await unlock()
  precondition(window.side.rows.map(\.url) == ["https://diary.test/"])
  precondition(window.side.rows[0].title == "Private ridge" && window.pendingMoves.isEmpty)
}

@MainActor
private func exerciseAddressMoves() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let child = try root.createIsolated(title: "Writing")
  let ordinary = Browsing(session: root)
  let isolated = Browsing(session: child)
  let address = "https://lake.test/notes?lake=north#trip"
  ordinary.submit(address)
  await ordinary.drain()
  guard let original = ordinary.active, let space = isolated.isolatedID else {
    fatalError("Missing origin or target")
  }
  ordinary.commit(original, url: address, share: true)
  ordinary.finished(original, title: "Journal", success: true)
  await ordinary.drain()

  func review() async -> AddressMove {
    openMove(original.tab, in: ordinary)
    ordinary.reviewAddress(original.tab, to: space)
    await ordinary.drain()
    guard case .confirmMove(let request) = ordinary.sheet else { fatalError("Missing review") }
    precondition(request.url == address && request.target.label == "Writing")
    return request
  }

  let first = await review()
  ordinary.sheet = nil
  ordinary.confirmAddress(first)
  await ordinary.drain()
  precondition(child.sidebar().rows.isEmpty && ordinary.active === original)
  let again = await review()
  ordinary.commit(original, url: address, share: false)
  ordinary.finished(original, title: nil, success: true)
  ordinary.confirmAddress(again)
  await ordinary.drain()
  precondition(child.sidebar().rows.isEmpty && ordinary.side.rows.count == 1)
  ordinary.commit(original, url: address, share: true)
  ordinary.finished(original, title: nil, success: true)
  original.input()
  ordinary.confirmAddress(await review())
  await ordinary.drain()
  isolated.refresh()
  precondition(ordinary.side.rows.isEmpty && ordinary.recovered.count == 1)
  precondition(
    ordinary.active === original && original.local && original.edited && !original.closed)
  precondition(isolated.pages.isEmpty && isolated.side.rows.count == 1)
  let copy = isolated.side.rows[0]
  precondition(copy.url == address && copy.id != original.tab && copy.title != "Journal")
  openMove(copy.id, in: isolated)
  isolated.reviewAddress(copy.id, to: ordinary.side.spaceId)
  await isolated.drain()
  guard case .confirmMove(let back) = isolated.sheet else { fatalError("Missing return review") }
  precondition(back.target.kind == .ordinary)
  isolated.confirmAddress(back)
  await isolated.drain()
  ordinary.refresh()
  precondition(isolated.side.rows.isEmpty && ordinary.side.rows.count == 1)
  precondition(ordinary.side.rows[0].url == address && ordinary.active === original)

  let protectedSession = try root.createProtected(
    ticket: root.beginProtected(), password: "A private trail by the lake")
  let secret = Browsing(session: protectedSession)
  let protectedID = protectedSession.partitionId()!
  let homeTab = ordinary.side.rows[0].id
  openMove(homeTab, in: ordinary)
  ordinary.reviewAddress(homeTab, to: protectedID)
  await ordinary.drain()
  guard case .confirmMove(let into) = ordinary.sheet else { fatalError("Missing protected review") }
  precondition(into.available && into.target.kind == .protected)
  precondition(into.target.label == "Protected Space 1")
  ordinary.confirmAddress(into)
  await ordinary.drain()
  secret.refresh()
  precondition(ordinary.side.rows.isEmpty && ordinary.active === original)
  precondition(secret.side.rows.count == 1 && secret.pages.isEmpty)
  let privateTab = secret.side.rows[0].id
  openMove(privateTab, in: secret)
  secret.reviewAddress(privateTab, to: space)
  await secret.drain()
  guard case .confirmMove(let through) = secret.sheet else { fatalError("Missing isolated review") }
  precondition(through.url == address && through.target.kind == .isolated)
  secret.confirmAddress(through)
  await secret.drain()
  isolated.refresh()
  precondition(secret.side.rows.isEmpty && ordinary.side.rows.isEmpty)
  precondition(isolated.pages.isEmpty && isolated.side.rows.count == 1)
  let newCopy = isolated.side.rows[0]
  precondition(newCopy.id != privateTab && newCopy.url == address)
  openMove(newCopy.id, in: isolated)
  isolated.reviewAddress(newCopy.id, to: protectedID)
  await isolated.drain()
  guard case .confirmMove(let stale) = isolated.sheet else { fatalError("Missing review") }
  secret.dispose()
  isolated.confirmAddress(stale)
  await isolated.drain()
  precondition(isolated.side.rows.count == 1 && isolated.pendingMoves.isEmpty)
  precondition(!child.addressTargets().contains { $0.id == protectedID })
  isolated.dispose()
  ordinary.dispose()
}
@MainActor
private func exerciseFileDownloads() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: root)
  browser.submit("https://lake.test")
  await browser.drain()
  guard let page = browser.active else { fatalError("Missing origin") }
  let received = browser.side.sequence
  var requests = [URL?]()
  var stops = 0
  func offered(_ url: String = "https://files.test/raw?token=redacted", _ length: Int64? = 5)
    -> FileDownload?
  {
    FileDownload(
      owner: page.key, url: url, suggested: "../notice.lnk", status: 200, expected: length,
      start: { requests.append($0) }, stop: { stops += 1 })
  }
  precondition(offered("file:///private") == nil)
  precondition(offered("https://user:pass@files.test") == nil)
  precondition(offered("https://files.test", 536_870_913) == nil)
  precondition(browser.acceptsFile(from: page))
  let rejected = offered()!
  precondition(rejected.info.name == "notice.bin" && rejected.info.origin == "https://files.test")
  browser.download = rejected
  precondition(!browser.acceptsFile(from: page))
  browser.dismissDownload()
  browser.confirmDownload(rejected)
  rejected.close()
  precondition(requests.count == 1 && requests[0] == nil && stops == 0)
  let file = offered()!
  browser.download = file
  browser.confirmDownload(file)
  browser.confirmDownload(file)
  precondition(requests.count == 2 && file.phase == .receiving)
  let path = file.url!
  precondition(
    path.lastPathComponent == "notice.bin" && !FileManager.default.fileExists(atPath: path.path))
  precondition(file.progress(3) && file.progress(1) && file.received == 3)
  precondition(!file.progress(6))
  try Data("shore".utf8).write(to: path)
  try file.finish()
  precondition(file.phase == .ready && file.received == 5)
  browser.dismissDownload(rejected)
  precondition(file === browser.download && FileManager.default.fileExists(atPath: path.path))
  browser.dismissDownload(file)
  precondition(!FileManager.default.fileExists(atPath: path.deletingLastPathComponent().path))
  precondition(stops == 0)
  let short = offered()!
  browser.download = short
  browser.confirmDownload(short)
  try Data([0, 1]).write(to: short.url!)
  do {
    try short.finish()
    fatalError("Allowed a truncated export")
  } catch {}
  browser.dismissDownload(short)
  let interrupted = offered("https://files.test/download", nil)!
  browser.download = interrupted
  browser.confirmDownload(interrupted)
  precondition(!interrupted.progress(536_870_913))
  let staged = interrupted.url!
  try Data("work".utf8).write(to: staged)
  browser.incoming("https://preview.test")
  precondition(
    browser.download == nil && stops == 1 && !FileManager.default.fileExists(atPath: staged.path))
  precondition(!browser.acceptsFile(from: browser.preview!))
  precondition(!browser.acceptsFile(from: page))
  browser.dismissPreview(foreground: true)
  browser.refresh()
  precondition(browser.side.sequence == received)
  browser.dispose()
}
// A verified file outlives its page, but not a dismissal, reset or lock.
@MainActor
private func exerciseReadyDownloads() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let bytes = Data("shore".utf8)
  var replies = [URL?]()
  var stops = 0

  func offer() async -> (BrowserPage, TestDriver, FileDownload) {
    browser.home()
    browser.message = nil
    browser.submit("https://lake.test/files")
    await browser.drain()
    let page = browser.active!
    browser.commit(page, url: page.url, share: true)
    browser.finished(page, title: "Files", success: true)
    await browser.drain()
    let file = FileDownload(
      owner: page.key, url: "https://files.test/notice", suggested: "notice.txt", status: 200,
      expected: Int64(bytes.count), start: { replies.append($0) }, stop: { stops += 1 })!
    browser.download = file
    return (page, mount(page, in: browser), file)
  }
  func receive(_ file: FileDownload) throws -> URL {
    browser.confirmDownload(file)
    precondition(file.phase == .receiving)
    try bytes.write(to: file.url!)
    return file.url!
  }
  func kept(_ file: FileDownload, at path: URL) -> Bool {
    browser.download === file && file.phase == .ready && file.url == path
      && (try? Data(contentsOf: path)) == bytes
  }
  func removed(_ file: FileDownload, at path: URL) -> Bool {
    browser.download == nil && file.phase == .closed && file.url == nil
      && !FileManager.default.fileExists(atPath: path.deletingLastPathComponent().path)
  }
  func navigate(_ page: BrowserPage) throws {
    let visit = session.currentVisit(tab: page.tab)!
    _ = try session.navigate(
      tab: visit.id, expected: visit.navigationId, url: "https://lake.test/peer")
    browser.refresh()
  }

  // An offer and an unfinished transfer still end with their page.
  let (asked, _, offered) = await offer()
  try session.closeTab(tab: asked.tab)
  browser.refresh()
  precondition(asked.closed && browser.download == nil && offered.phase == .closed)
  precondition(replies.count == 1 && replies[0] == nil && stops == 0)
  let (moving, _, partial) = await offer()
  let unfinished = try receive(partial)
  moving.input()
  try navigate(moving)
  precondition(moving.local && removed(partial, at: unfinished) && stops == 1)

  // A peer closes the tab. The page goes, and Cancel removes the file.
  let (closed, closedView, first) = await offer()
  let firstPath = try receive(first)
  try first.finish()
  try session.closeTab(tab: closed.tab)
  browser.refresh()
  precondition(closed.closed && closedView.destroyed && closed.driver == nil)
  precondition(kept(first, at: firstPath))
  browser.dismissDownload(first)
  precondition(removed(first, at: firstPath))

  // Only an unfinished transfer keeps a hidden page from being unloaded.
  let (idle, _, second) = await offer()
  let secondPath = try receive(second)
  browser.home()
  browser.trim(0)
  precondition(!idle.closed && browser.download === second)
  try second.finish()
  browser.trim(0)
  precondition(idle.closed)
  precondition(kept(second, at: secondPath))
  browser.resetSites()
  await browser.drain()
  precondition(removed(second, at: secondPath))

  // A link waits until the file is saved or cancelled, then opens once.
  let profile = AppleProfile { _, _ in session }
  profile.browser = browser
  let (_, _, saving) = await offer()
  let savingPath = try receive(saving)
  try saving.finish()
  let access = browser.access!
  access.start(title: "Diary")
  precondition(access.prompt != nil)
  profile.preview(URL(string: "https://arrival.test/older")!)
  profile.preview(URL(string: "https://arrival.test/")!)
  profile.openIncoming()
  precondition(access.prompt == nil && browser.preview == nil)
  precondition(kept(saving, at: savingPath))
  browser.dismissDownload(saving)
  precondition(removed(saving, at: savingPath))
  profile.openIncoming()
  precondition(browser.preview?.url == "https://arrival.test/")
  browser.dismissPreview(foreground: true)
  profile.openIncoming()
  precondition(browser.preview == nil)

  // An inactive scene removes an isolated Space from view. Its file and a
  // link that arrives meanwhile both wait for Files.
  access.open(nil, title: "Work", from: browser)
  await browser.drain()
  guard let work = access.isolated else { fatalError("Missing isolated window") }
  work.submit("https://lake.test/files")
  await work.drain()
  let source = work.active!
  work.commit(source, url: source.url, share: true)
  work.finished(source, title: "Files", success: true)
  await work.drain()
  let waiting = FileDownload(
    owner: source.key, url: "https://files.test/notice", suggested: "notice.txt", status: 200,
    expected: Int64(bytes.count), start: { _ in }, stop: {})!
  work.download = waiting
  work.confirmDownload(waiting)
  let waitingPath = waiting.url!
  try bytes.write(to: waitingPath)
  try waiting.finish()
  work.cancelRequests()
  access.close()
  work.sheet = nil
  work.reveal = false
  work.offered = nil
  work.present(false)
  profile.preview(URL(string: "https://arrival.test/work")!)
  profile.openIncoming()
  work.present(true)
  profile.openIncoming()
  precondition(access.isolated === work && work.preview == nil)
  precondition(work.download === waiting && waiting.phase == .ready)
  precondition((try? Data(contentsOf: waitingPath)) == bytes)
  work.dismissDownload(waiting)
  precondition(
    !FileManager.default.fileExists(atPath: waitingPath.deletingLastPathComponent().path))
  profile.openIncoming()
  precondition(work.preview?.url == "https://arrival.test/work")
  work.dismissPreview(foreground: true)
  access.main(from: work)
  precondition(access.isolated == nil && browser.download == nil)

  // A peer changes the address while the page has a draft.
  let (draft, _, third) = await offer()
  let thirdPath = try receive(third)
  try third.finish()
  draft.input()
  try navigate(draft)
  precondition(draft.local && !draft.closed && browser.active !== draft)
  precondition(kept(third, at: thirdPath))
  browser.hide(confirmed: true)
  precondition(removed(third, at: thirdPath))
  await browser.drain()
  precondition(stops == 1 && replies.count == 6)
}
@MainActor
private func exerciseSiteQuestions() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: root)
  let site = SiteQuestion.source(scheme: "https", host: "lake.test", port: 8443)!
  precondition(site == "https://lake.test:8443/")
  precondition(
    SiteQuestion.source(scheme: "https", host: "lake.test", port: 0) == "https://lake.test/")
  precondition(
    SiteQuestion.source(scheme: "https", host: "2001:db8::1", port: 443) == "https://[2001:db8::1]/"
  )
  precondition(SiteQuestion.source(scheme: "file", host: "lake.test", port: 0) == nil)
  precondition(SiteQuestion.source(scheme: "https", host: "other@lake.test", port: 0) == nil)
  browser.submit(site + "start")
  await browser.drain()
  let page = browser.active!
  var replies = [String?]()
  func prompt(_ origin: String, _ kind: SiteQuestion.Kind = .prompt) {
    browser.ask(
      kind, from: page, source: origin, message: "Map name", initial: kind == .prompt ? "Hill" : ""
    ) {
      replies.append($0)
    }
  }
  prompt(site)
  browser.commit(page, url: page.url, share: true)
  browser.finished(page, title: "Trail", success: true)
  await browser.drain()
  let revision = root.revision()
  prompt("https://lake.test")
  prompt("https://lake.test.evil:8443")
  prompt("http://lake.test:8443")
  precondition(replies == [nil, nil, nil, nil] && browser.question == nil)
  replies.removeAll()
  prompt(site)
  let ask = browser.question!
  precondition(ask.text.origin == "https://lake.test:8443" && ask.text.initial == "Hill")
  precondition(!browser.acceptsFile(from: page))
  browser.answer(ask, value: "invalid\nanswer")
  browser.answer(ask, value: String(repeating: "☁️", count: 1024))
  precondition(replies.isEmpty && browser.question === ask)
  browser.answer(ask, value: "Willow pass")
  browser.answer(ask, value: "Late")
  prompt(site, .confirm)
  let confirm = browser.question!
  browser.answer(confirm, value: "Arbitrary value")
  precondition(browser.question === confirm)
  browser.answer(confirm, value: "")
  prompt(site, .alert)
  browser.answer(browser.question!, value: "")
  prompt(site)
  precondition(browser.question == nil && replies == ["Willow pass", "", "", nil])
  precondition(root.revision() == revision && root.recent().map(\.title) == ["Trail"])
  page.dialogsLeft = 3
  prompt(site)
  let hidden = browser.question!
  browser.home()
  browser.answer(hidden, value: "Stale")
  precondition(browser.question == nil && replies.count == 5 && replies.last! == nil)
  browser.select(page.tab)
  page.dialogsLeft = 3
  prompt(site)
  browser.incoming("https://ridge.test/")
  precondition(browser.question == nil && replies.count == 6)
  browser.dismissPreview(foreground: true)
  page.dialogsLeft = 3
  prompt(site)
  let last = browser.question!
  await browser.drain()
  try root.closeTab(tab: page.tab)
  browser.refresh()
  browser.answer(last, value: "Stale")
  precondition(browser.question == nil && replies.count == 7 && replies.last! == nil)
  browser.dispose()
}
private func exerciseUploadCopies() throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
  defer { try? FileManager.default.removeItem(at: directory) }
  let original = directory.appendingPathComponent("雪.txt")
  let other = directory.appendingPathComponent("b", isDirectory: true)
  try FileManager.default.createDirectory(at: other, withIntermediateDirectories: false)
  let second = other.appendingPathComponent("雪.txt")
  try Data("snow".utf8).write(to: original)
  try Data("ice".utf8).write(to: second)
  let link = directory.appendingPathComponent("alias")
  try FileManager.default.createSymbolicLink(at: link, withDestinationURL: original)
  let hidden = directory.appendingPathComponent(".private")
  try Data("draft".utf8).write(to: hidden)
  let cloud = URL(string: "https://water.example/private")!
  for files in [
    [], [other], [cloud], [original, hidden], [link], Array(repeating: original, count: 17),
  ] {
    let choice = try? UploadCopies.prepare(files, remaining: 100)
    precondition(choice == nil)
  }
  let large = try? UploadCopies.prepare([original, second], remaining: 6)
  precondition(large == nil)
  let copies = try UploadCopies.prepare([original, second], remaining: 7)
  precondition(copies.entries.map(\.bytes) == [4, 3] && copies.size == 7)
  try Data("later".utf8).write(to: original)
  let urls = copies.entries.map(\.url)
  precondition(urls[0] != urls[1] && !urls.contains(original) && !urls.contains(second))
  precondition(urls.allSatisfy { $0.lastPathComponent == "雪.txt" })
  let contents = try urls.map { try String(contentsOf: $0, encoding: .utf8) }
  precondition(contents == ["snow", "ice"])
  copies.remove()
  precondition(urls.allSatisfy { !FileManager.default.fileExists(atPath: $0.path) })
  precondition(FileManager.default.fileExists(atPath: original.path))
}
@MainActor
private func exerciseUploadReview() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: root)
  let original = directory.appendingPathComponent("Mountain trail.txt")
  try Data("safe".utf8).write(to: original)
  let origin = "https://lake.test:8443"
  browser.submit(origin + "/notes?private=true")
  await browser.drain()
  let page = browser.active!
  var sent = [[URL]?]()
  func prompt(_ source: String, many: Bool = false) {
    browser.requestFiles(from: page, source: source, multiple: many) { sent.append($0) }
  }
  prompt(origin)
  browser.commit(page, url: page.url, share: true)
  browser.finished(page, title: "Lakes", success: true)
  await browser.drain()
  prompt("https://lake.test")
  prompt("https://lake.test:8443@evil.test")
  precondition(sent == [nil, nil, nil])
  sent.removeAll()
  let revision = root.revision()
  prompt(origin)
  let canceled = browser.upload!
  precondition(
    canceled.origin == origin && canceled.phase == .request && !browser.acceptsFile(from: page))
  var asked = false
  browser.ask(.confirm, from: page, source: origin, message: "Unrelated") { asked = $0 == nil }
  precondition(asked && browser.question == nil)
  precondition(canceled.choose() && !canceled.choose())
  browser.reveal = true
  browser.reveal = false
  prompt(origin, many: true)
  let current = browser.upload!
  await browser.prepareUpload(canceled, files: [original])
  browser.shareUpload(canceled)
  precondition(browser.upload === current && sent == [nil])
  precondition(current.choose())
  await browser.prepareUpload(current, files: [original, original])
  let draft = current.copies!.entries[0].url
  precondition(current.phase == .review && current.copies?.size == 8 && !page.edited)
  browser.cancelUpload(current)
  browser.shareUpload(current)
  precondition(!FileManager.default.fileExists(atPath: draft.path) && sent == [nil, nil])
  prompt(origin)
  let write = browser.upload!
  precondition(write.choose())
  await browser.prepareUpload(write, files: [original])
  precondition(sent.count == 2)
  browser.shareUpload(write)
  browser.shareUpload(write)
  precondition(sent.count == 3 && page.edited && browser.upload == nil)
  let shared = sent[2]!.first!
  precondition(shared != original && shared.lastPathComponent == original.lastPathComponent)
  let copied = try Data(contentsOf: shared)
  precondition(copied == Data("safe".utf8))
  precondition(root.revision() == revision)
  prompt(origin)
  let stale = browser.upload!
  precondition(stale.choose())
  browser.commit(page, url: origin + "/other", share: true)
  await browser.prepareUpload(stale, files: [original])
  precondition(sent.count == 4 && sent[3] == nil && browser.upload == nil)
  await browser.drain()
  browser.dispose()
  precondition(!FileManager.default.fileExists(atPath: shared.path))
  precondition(FileManager.default.fileExists(atPath: original.path))
}
@MainActor
private func openMove(_ id: String, in window: Browsing) {
  window.sheet = .move(TabPickup(window.side.item(id)!, in: window.side))
}

/// A split made after pickup survives a move that would take a tab out of it.
/// The same moves work for a split the user saw.
@MainActor
private func exerciseSeenSplits() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let home = browser.side.spaceId
  let work = try session.createSpace(title: "Work")
  let folder = try session.perform(action: .newFolder, selected: work, value: "Trips")
  let near = try session.perform(action: .newFolder, selected: home, value: "Nearby")
  let a = try session.openUrl(space: home, url: "https://lake.test/a").id
  let b = try session.openUrl(space: home, url: "https://lake.test/b").id
  let tile = try session.openUrl(space: home, url: "https://lake.test/tile").id
  try session.relocate(item: tile, placement: .essentials, anchor: "")
  browser.refresh()

  let trips = session.workspace(space: work).item(folder)!
  let early = TabPickup(browser.side.item(a)!, in: browser.side)
  browser.mark(browser.side.item(a)!)
  let marked = browser.selectionPickup!
  browser.resetSelection()
  precondition(early.originalGrids.isEmpty && marked.picks.count == 1)
  // Split in the core to stand in for another device. The position stays the
  // same, so only the split identity can reject these moves.
  try session.splitTabs(first: a, second: b, stacked: false)
  let grid = session.layout(tab: a)!
  precondition(session.workspace(space: home).item(a)?.positionId == early.originalPosition)
  let moves: [@MainActor () -> Void] = [
    { browser.move(early, .space, work) },
    { browser.move(early, to: trips, in: work) },
    { browser.move(early, .essentials) },
    { browser.place(early, .before, tile) },
    { browser.place(marked, .after, tile) },
  ]
  for move in moves {
    browser.message = nil
    move()
    await browser.drain()
    precondition(browser.message != nil)
    precondition(session.layout(tab: a)?.gridId == grid.gridId)
    precondition(session.layout(tab: a)?.revision == grid.revision)
    precondition(browser.side.item(a)?.positionId == early.originalPosition)
    precondition(session.workspace(space: work).rows.map(\.id) == [folder])
    precondition(browser.side.essentials.map(\.id) == [tile])
  }

  // Moves that keep the split together still work with the old pickup.
  browser.message = nil
  browser.place(early, .inside, near)
  await browser.drain()
  precondition(browser.message == nil && browser.side.item(a)?.parentId == near)
  precondition(session.layout(tab: a)?.gridId == grid.gridId)

  // A later swap keeps the split's identity. The user can still take the tab out.
  let seen = TabPickup(browser.side.item(a)!, in: browser.side)
  precondition(seen.originalGrids == [grid.gridId] && seen.pick == browser.side.item(a)!.pick)
  let current = session.layout(tab: a)!
  browser.swapPane(current, tab: a)
  await browser.drain()
  precondition(browser.message == nil && session.layout(tab: a)?.revision != current.revision)
  browser.move(seen, to: trips, in: work)
  await browser.drain()
  precondition(browser.message == nil && session.layout(tab: b) == nil)
  precondition(session.workspace(space: work).item(a)?.parentId == folder)
  precondition(browser.side.item(b) != nil)
}

/// Split with… only applies to the Space, positions and layout it was opened on.
@MainActor
private func exerciseSplitWith() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.openBrowser(directory: directory.path, storage: TestDeviceStorage())
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let home = browser.side.spaceId
  let work = try session.createSpace(title: "Work")
  let tabs = try ["a", "b", "c", "d", "e", "f"].map {
    try session.openUrl(space: home, url: "https://lake.test/\($0)").id
  }
  let (a, b, c, d) = (tabs[0], tabs[1], tabs[2], tabs[3])
  browser.wide = true
  browser.refresh()
  browser.select(d)
  await browser.drain()
  let draft = browser.active!
  draft.input()
  func open(_ id: String) -> SplitSource {
    browser.openSplit(browser.side.item(id)!)
    guard case .split(let source) = browser.sheet else { fatalError("Missing split choices") }
    return source
  }
  func rejected() {
    precondition(browser.message != nil && browser.sheet == nil)
    precondition(browser.selected == d && browser.active === draft && draft.edited)
    browser.message = nil
  }

  // A peer moves both tabs before the queued save. They stay separate there.
  let first = open(a)
  browser.split(first, with: browser.side.item(b)!.pick, stacked: false)
  for id in [a, b] { try session.relocate(item: id, placement: .space, anchor: work) }
  await browser.drain()
  precondition(session.layout(tab: a) == nil && session.layout(tab: b) == nil)
  rejected()

  // The split is not on screen. A peer resizes it while the choices are open.
  for id in [a, b] { try session.relocate(item: id, placement: .space, anchor: home) }
  try session.splitTabs(first: a, second: b, stacked: false)
  browser.refresh()
  let grid = session.layout(tab: a)!
  let old = open(a)
  precondition(browser.layout == nil && old.revision == grid.revision)
  try session.setDivider(
    grid: grid.gridId, expected: grid.revision, divider: grid.dividers[0].id, percent: 35,
    stacked: false)
  let resized = session.layout(tab: a)!
  browser.refresh()
  browser.split(old, with: browser.side.item(c)!.pick, stacked: true)
  await browser.drain()
  precondition(session.layout(tab: a)?.revision == resized.revision)
  precondition(session.layout(tab: c) == nil)
  rejected()

  // Fresh choices add the tab beside its target and focus the target.
  browser.split(open(a), with: browser.side.item(c)!.pick, stacked: true)
  await browser.drain()
  precondition(browser.message == nil && browser.selected == a)
  precondition(session.layout(tab: a)?.panes.map(\.tab) == [a, c, b])
  precondition(session.layout(tab: a)?.gridId == grid.gridId && draft.edited && !draft.closed)

  // Another sheet opened during the save keeps its input and the current page.
  browser.select(d)
  browser.split(open(tabs[4]), with: browser.side.item(tabs[5])!.pick, stacked: false)
  browser.sheet = browser.newTabPanel
  await browser.drain()
  precondition(session.layout(tab: tabs[4])?.panes.map(\.tab) == [tabs[4], tabs[5]])
  precondition(browser.sheet == .newTab(home) && browser.message == nil)
  precondition(browser.selected == d && browser.active === draft)
  precondition(browser.pages[tabs[4]] == nil && browser.pages[tabs[5]] == nil)
}

/// A folder carries the splits of every tab below it, folded or not.
/// A split made after pickup keeps the folder in its Space until the user picks it up again.
@MainActor
private func exerciseSeenFolderSplits() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let home = browser.side.spaceId
  let work = try session.createSpace(title: "Work")
  let trips = try session.perform(action: .newFolder, selected: work, value: "Trips")
  let pack = try session.perform(action: .newFolder, selected: home, value: "Pack")
  let inner = try session.perform(action: .newFolder, selected: home, value: "Maps")
  try session.relocate(item: inner, placement: .inside, anchor: pack)
  var tabs: [String] = []
  for (name, parent) in [("a", pack), ("b", pack), ("c", inner), ("d", "")] {
    let id = try session.openUrl(space: home, url: "https://lake.test/\(name)").id
    if !parent.isEmpty { try session.relocate(item: id, placement: .inside, anchor: parent) }
    tabs.append(id)
  }
  let (a, b, c, d) = (tabs[0], tabs[1], tabs[2], tabs[3])
  browser.folded = [pack, inner]
  browser.refresh()

  let target = session.workspace(space: work).item(trips)!
  let early = TabPickup(browser.side.item(pack)!, in: browser.side)
  precondition(early.folder && early.originalGrids.isEmpty && early.tabs.isEmpty)
  // Split in the core to stand in for another device. One split stays inside
  // the folder and one reaches a tab outside it. Leaving the Space ends both.
  try session.splitTabs(first: a, second: b, stacked: false)
  try session.splitTabs(first: c, second: d, stacked: true)
  let within = session.layout(tab: a)!
  let across = session.layout(tab: c)!
  precondition(session.workspace(space: home).item(pack)?.positionId == early.originalPosition)
  let moves: [@MainActor () -> Void] = [
    { browser.move(early, .space, work) },
    { browser.move(early, to: target, in: work) },
  ]
  for move in moves {
    browser.message = nil
    move()
    await browser.drain()
    precondition(browser.message != nil)
    for seen in [within, across] {
      let now = session.layout(tab: seen.panes[0].tab)
      precondition(now?.gridId == seen.gridId && now?.revision == seen.revision)
    }
    precondition(browser.side.item(pack)?.positionId == early.originalPosition)
    precondition(browser.side.item(c)?.parentId == inner)
    precondition(session.workspace(space: work).rows.map(\.id) == [trips])
  }

  // The folded rows still give one ID per split.
  precondition(browser.folded == [pack, inner])
  let fresh = TabPickup(browser.side.item(pack)!, in: browser.side)
  precondition(fresh.originalPosition == early.originalPosition)
  precondition(fresh.originalGrids.count == 2)
  precondition(Set(fresh.originalGrids) == [within.gridId, across.gridId])
  precondition(fresh.pick.gridIds == fresh.originalGrids)
  precondition(fresh.excludes(in: browser.side) == [pack, inner, a, b, c])
  var drag = TabDragSession()
  let data = drag.begin(browser.side.item(pack)!, in: browser.side)
  precondition(drag.claim(data, for: drag.pickup!.token)?.originalGrids == fresh.originalGrids)

  browser.message = nil
  browser.move(fresh, to: target, in: work)
  await browser.drain()
  let moved = session.workspace(space: work)
  precondition(browser.message == nil && browser.side.item(pack) == nil)
  precondition(moved.item(pack)?.parentId == trips && moved.item(c)?.parentId == inner)
  precondition(session.layout(tab: d) == nil && browser.side.item(d) != nil)
}

@MainActor
private func exerciseTabPositions() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: session)
  defer { browser.dispose() }
  let space = browser.side.spaceId
  let folder = try session.perform(action: .newFolder, selected: space, value: "Trail")
  let link = try session.openUrl(space: space, url: "https://lake.test/first")
  let second = try session.openUrl(space: space, url: "https://ridge.test/wiki")
  browser.refresh()
  let row = browser.side.item(link.id)!
  let pickup = TabPickup(row, in: browser.side)
  precondition(pickup.token != TabPickup(row, in: browser.side).token)
  precondition(
    pickup.choices(in: browser.side, for: .inside, matching: "trail").map(\.id) == [folder])
  precondition(
    pickup.choices(in: browser.side, for: .after, matching: "Wiki").map(\.id) == [second.id])
  var drag = TabDragSession()
  let first = drag.begin(row, in: browser.side)
  let expired = drag.pickup!.token
  let data = drag.begin(row, in: browser.side)
  let ticket = drag.pickup!.token
  precondition(String(data: data, encoding: .utf8) == ticket.uuidString)
  precondition(drag.claim(first, for: expired) == nil)
  precondition(drag.claim(first, for: ticket) == nil)
  precondition(drag.claim(nil, for: ticket) == nil)
  precondition(drag.claim(data, for: ticket)?.source == link.id)
  precondition(drag.claim(data, for: ticket) == nil)
  let parent = browser.side.item(folder)!
  let size = CGSize(width: 80, height: 50)
  func target(_ row: Row, y: CGFloat = 25, tile: Bool = false, rtl: Bool = false) -> DropTarget? {
    pickup.target(on: row, tile: tile, rtl: rtl, at: CGPoint(x: 10, y: y), size: size)
  }
  precondition(target(parent, y: 1) == .before && target(parent, y: 49) == .after)
  precondition(target(parent) == .inside && target(row) == nil)
  let other = browser.side.item(second.id)!
  precondition(
    target(other, tile: true) == .before && target(other, tile: true, rtl: true) == .after)
  browser.folded.insert(folder)
  browser.place(pickup, .inside, folder)
  await browser.drain()
  precondition(browser.side.item(link.id)?.parentId == folder && !browser.folded.contains(folder))
  precondition(!pickup.current(in: browser.side))
  let subtree = TabPickup(parent, in: browser.side)
  precondition(
    subtree.choices(in: browser.side, for: .before, matching: "").map(\.id) == [second.id])
  browser.place(subtree, .after, link.id)
  browser.place(pickup, .after, second.id)
  await browser.drain()
  precondition(browser.side.item(link.id)?.parentId == folder)
  let renewed = TabPickup(browser.side.item(link.id)!, in: browser.side)
  browser.place(renewed, .after, second.id)
  await browser.drain()
  precondition(browser.side.rows.map(\.id) == [folder, second.id, link.id])
  browser.folded.insert(folder)
  browser.createFolder("Hotels", under: folder)
  await browser.drain()
  precondition(browser.side.rows[1].parentId == folder && browser.folded.isEmpty)
  let hotels = browser.side.rows[1]
  browser.mark(browser.side.item(link.id)!)
  browser.mark(browser.side.item(second.id)!)
  let ordered = browser.selectionPickup!
  precondition(ordered.picks.map(\.id) == [second.id, link.id])
  let token = browser.drag.begin(ordered)
  precondition(browser.drag.claim(token, for: ordered.token) == ordered)
  precondition(
    !ordered.choices(in: browser.side, for: .before, matching: "").contains(where: {
      $0.id == link.id
    }))
  browser.place(ordered, .inside, hotels.id)
  await browser.drain()
  precondition(
    browser.marked.isEmpty && browser.side.rows.suffix(2).allSatisfy { $0.parentId == hotels.id })
  precondition(!ordered.current(in: browser.side))
  browser.mark(browser.side.item(link.id)!)
  browser.mark(browser.side.item(second.id)!)
  browser.group(browser.selectionPickup!, title: "Reviews")
  await browser.drain()
  let group = browser.side.rows[2]
  precondition(group.parentId == hotels.id && group.title == "Reviews")
  precondition(browser.side.rows.suffix(2).allSatisfy { $0.parentId == group.id })
  precondition(browser.active == nil)
  browser.mark(browser.side.item(link.id)!)
  browser.mark(browser.side.item(second.id)!)
  browser.split(browser.selectionPickup!, stacked: true)
  await browser.drain()
  precondition(browser.selected == second.id && browser.layout?.dividers.first?.vertical == true)
  precondition(browser.marked.isEmpty && browser.pages[link.id] == nil)

  let extra = try session.openUrl(space: space, url: "https://ridge.test/photo")
  browser.refresh()
  let target = browser.side.item(second.id)!.pick
  let source = browser.pickup(browser.side.item(extra.id)!)
  precondition(browser.splitDestination(source, on: link.id) == nil)
  precondition(browser.splitDestination(source, on: second.id) == target)
  precondition(browser.splitDestination(browser.pickup(hotels), on: second.id) == nil)
  precondition(
    browser.splitDestination(browser.pickup(browser.side.item(link.id)!), on: second.id) == target)
  browser.dock(source, on: target, edge: splitEdge(x: 0.3, y: 0.91)!)
  await browser.drain()
  precondition(browser.selected == extra.id && browser.layout?.panes.count == 3)
  precondition(browser.layout?.panes.map(\.tab) == [second.id, extra.id, link.id])
  browser.wide = true
  precondition(browser.panes == [second.id, extra.id])
  let inner = browser.visibleDivider!
  let grid = browser.layout!
  precondition(inner.vertical && inner.id != grid.dividers[0].id)
  try session.setDivider(
    grid: grid.gridId, expected: grid.revision, divider: inner.id, percent: 62, stacked: true)
  browser.refresh()
  precondition(browser.visibleDivider?.firstPercent == 62)
  precondition(browser.layout!.dividers[0].firstPercent == grid.dividers[0].firstPercent)
  browser.select(link.id)
  precondition(browser.panes == [second.id, link.id] && browser.visibleDivider == nil)
  browser.select(second.id, keepingPair: true)
  await browser.drain()
  browser.refresh()
  precondition(browser.panes == [second.id, link.id])
  browser.select(second.id)
  precondition(browser.panes == [second.id, extra.id] && browser.visibleDivider?.id == inner.id)
  browser.wide = false
  browser.select(second.id)
  precondition(browser.splitDestination(source, on: second.id) == nil)
  browser.dock(source, on: target, edge: .top)
  await browser.drain()
  precondition(browser.selected == second.id && browser.message == nil)

  let before = browser.side.rows
  let draft = browser.active!
  draft.input()
  browser.mark(browser.side.item(second.id)!)
  browser.mark(browser.side.item(link.id)!)
  browser.reviewClose(browser.selectionPickup!)
  await browser.drain()
  guard case .confirmClose(let cancelled) = browser.sheet else { fatalError() }
  browser.sheet = nil
  browser.closeSelection(cancelled)
  await browser.drain()
  precondition(browser.side.rows == before && browser.marked.count == 2)
  browser.reviewClose(browser.selectionPickup!)
  await browser.drain()
  guard case .confirmClose(let review) = browser.sheet else { fatalError() }
  precondition(review.picks.count == 2)
  browser.closeSelection(review)
  await browser.drain()
  precondition(browser.side.rows.count == before.count - 2 && browser.marked.isEmpty)
  precondition(browser.recovered == [browser.selected] && browser.active === draft)
  precondition(session.savedTabs(space: space).count == 2)
  browser.restore()
  await browser.drain()
  precondition(browser.side.rows.map(\.url) == before.map(\.url))
  precondition(browser.active?.url == link.url && browser.selected != link.id)
  precondition(browser.layout == nil)
  precondition(browser.pages[browser.recovered.first!] === draft && draft.edited)
  precondition(session.savedTabs(space: space).isEmpty)

  // This time, close the whole split. A narrow screen loads only the selected pane.
  let pair = browser.side.rows.filter { $0.parentId == group.id }
  try session.splitTabs(first: pair[1].id, second: pair[0].id, stacked: true)
  browser.refresh()
  let previous = browser.layout!
  for row in pair { browser.mark(row) }
  browser.reviewClose(browser.selectionPickup!)
  await browser.drain()
  guard case .confirmClose(let complete) = browser.sheet else { fatalError() }
  browser.closeSelection(complete)
  await browser.drain()
  browser.restore()
  await browser.drain()
  let next = browser.layout!
  let members = browser.side.rows.filter { $0.parentId == group.id }
  precondition(next.gridId != previous.gridId && next.dividers.first?.vertical == true)
  precondition(next.panes.map(\.tab) == members.reversed().map(\.id))
  precondition(browser.active?.url == link.url && browser.pages[members[0].id] == nil)
  precondition(browser.pages[browser.recovered.first!] === draft && draft.edited)
}
// Arguments and logs never carry codes. The JVM parent owns the other end
// of these pipes, which stand in for the QR and user-verified digits.
@MainActor
func exercisePersonalLink(directory: String) async throws {
  func send(_ text: String) throws {
    try FileHandle.standardOutput.write(contentsOf: Data((text + "\n").utf8))
  }
  func receive() throws -> String {
    guard let line = readLine(), !line.isEmpty else { throw CocoaError(.fileReadCorruptFile) }
    return line
  }
  func seen(_ url: String, on session: Session) async throws {
    for _ in 0..<900 {
      let side = session.sidebar()
      if side.connected && side.pending == 0 && side.rows.contains(where: { $0.url == url }) {
        return
      }
      try await Task.sleep(for: .milliseconds(10))
    }
    fatalError("Missing linked tab")
  }

  let first = try Session.openBrowser(directory: directory + "/owner", storage: TestDeviceStorage())
  _ = try first.openUrl(space: "", url: "https://local.test/")
  let setup = DeviceSetup(session: first)
  precondition(setup.page?.step == .enter && setup.acceptsCode && !setup.canCancel)
  _ = await setup.submit(try receive())
  precondition(setup.page?.step == .first && setup.canCancel && !first.sidebar().paired)
  guard case .connected(let owner?) = await setup.submit() else {
    fatalError("Could not start sync")
  }
  precondition(owner.sidebar().rows.isEmpty)
  let approval = DeviceSetup(session: owner)
  precondition(approval.page?.step == .linked)
  _ = await approval.submit()
  guard let link = approval.invitation(), let png = approval.image() else {
    fatalError("Missing invitation")
  }
  precondition(png.starts(with: [137, 80, 78, 71]))
  precondition(DeviceSetup.recognizes(link))
  precondition(!DeviceSetup.recognizes("https://example.test/"))
  precondition(!DeviceSetup.recognizes(link + " "))
  precondition(!DeviceSetup.recognizes(link + String(repeating: "x", count: 768)))
  try send(link)
  let digits = try receive()
  guard let outgoing = approval.waiting, await approval.waitForPeer(outgoing) else {
    fatalError("Missing approval request")
  }
  precondition(approval.page == outgoing)
  _ = await approval.submit()
  precondition(
    approval.page?.step == .approve && approval.invitation() == nil && approval.image() == nil)
  _ = await approval.submit(digits == "00000000" ? "11111111" : "00000000")
  precondition(approval.page?.step == .approve && approval.failure != nil)
  _ = await approval.submit(digits)
  precondition(approval.page?.step == .sent && approval.failure == nil)
  try send("approved")
  try await seen("https://android.test/", on: owner)
  guard let sent = approval.waiting, await approval.waitForPeer(sent),
    case .connected(nil) = await approval.submit()
  else { fatalError("Missing confirmation") }
  _ = try owner.openUrl(space: "", url: "https://apple.test/")

  // Reverse roles on a fresh Swift client, including dismissing the check sheet.
  func linkAdditionalDevice() async throws -> Session {
    let local = try Session.openBrowser(directory: directory + "/new", storage: TestDeviceStorage())
    _ = try local.openUrl(space: "", url: "https://local-swift.test/")
    let joining = DeviceSetup(session: local)
    _ = await joining.submit(try receive())
    precondition(joining.page?.step == .review && joining.verification() == nil)
    precondition(joining.waiting == nil)
    _ = await joining.submit()
    let resumed = DeviceSetup(session: local)
    guard let code = resumed.verification() else { fatalError("Missing verification") }
    precondition(code.count == 9 && code == joining.verification())
    try send(code.replacingOccurrences(of: " ", with: ""))
    guard try receive() == "approved" else { fatalError("Missing approval") }
    guard let request = resumed.waiting else { fatalError("Missing request") }
    let paused = Task { await resumed.waitForPeer(request) }
    paused.cancel()
    let dismissed = await paused.value
    precondition(!dismissed && resumed.waiting == request && !local.sidebar().paired)
    guard await resumed.waitForPeer(request), case .connected(let last?) = await resumed.submit() else {
      fatalError("Request not installed")
    }
    return last
  }
  let last = try await linkAdditionalDevice()
  try await seen("https://apple.test/", on: last)
  precondition(last.sidebar().rows.count == 2 && first.sidebar().rows.count == 1)
  _ = try last.openUrl(space: "", url: "https://another.test/")
  try await seen("https://another.test/", on: owner)
  let window = Browsing(session: last)
  precondition(last.canCopyLocalTabs())
  window.listLocalTabs()
  window.sheet = nil
  await window.drain()
  precondition(window.localCopy == nil && window.sheet == nil)

  func reviewLocalTabs() async throws -> String {
    window.listLocalTabs()
    await window.drain()
    guard case .choices(let index) = window.localCopy?.content else {
      fatalError("Missing local Spaces")
    }
    precondition(index.groups.count == 1 && index.groups[0].tabs == 1)
    window.reviewLocalGroup(0)
    await window.drain()
    guard case .review(let review) = window.localCopy?.content else { fatalError("Missing review") }
    precondition(review.items.map(\.url) == ["https://local-swift.test/"])
    return review.ticket
  }
  let cancelled = try await reviewLocalTabs()
  window.sheet = nil
  precondition((try? last.confirmLocalTabs(ticket: cancelled)) == nil)
  precondition(owner.sidebar().spaces.count == 1)
  _ = try await reviewLocalTabs()
  window.confirmLocalCopy()
  window.confirmLocalCopy()
  await window.drain()
  let destination = window.side.spaceId
  precondition(window.sheet == nil && window.localCopy == nil)
  precondition(window.side.rows.map(\.url) == ["https://local-swift.test/"])
  precondition(window.pages.isEmpty && window.selected.isEmpty)
  for _ in 0..<900 {
    if owner.workspace(space: destination).spaceId == destination
      && owner.workspace(space: destination).rows.count == 1
    {
      break
    }
    try await Task.sleep(for: .milliseconds(10))
  }
  precondition(owner.workspace(space: destination).rows.map(\.url) == ["https://local-swift.test/"])
  window.listLocalTabs()
  await window.drain()
  guard case .choices(let again) = window.localCopy?.content else {
    fatalError("Missing repeat review")
  }
  precondition(again.groups.first?.tabs == 0 && again.groups.first?.skipped == 1)
  window.sheet = nil
  let original = try await window.switchProfile()
  precondition(original.sidebar().rows.map(\.url) == ["https://local-swift.test/"])
  precondition(!original.sidebar().paired && original.canSwitchProfile())
  precondition(last.sidebar().rows.count == 3)
  try send("complete")
  guard try receive() == "list" else { fatalError("Missing linked device request") }
  let management = LinkedDevices(session: owner)
  await management.load()
  let removed = last.sidebar()
  precondition(removed.rows.count == 3)
  precondition(management.peers.count == 3 && management.peers.first?.current == true)
  try send("ready")
  let survivor = try receive()
  let lost = management.peers.first { !$0.current && $0.id != survivor }!
  await management.load(removing: lost)
  precondition(
    management.peers.count == 2 && management.notice != nil && management.errorText == nil)
  _ = try owner.openUrl(space: "", url: "https://after.test/")
  try send("removed")
  try await seen("https://returned.test/", on: owner)
  precondition(last.sidebar().rows.count == 3)
  let kit = DeviceSetup(session: owner)
  _ = await kit.submit(backup: true)
  precondition(kit.page?.step == .beforeBackup && kit.canCancel)
  _ = await kit.submit()
  guard let secret = kit.invitation(), let qr = kit.image() else {
    fatalError("Missing recovery code")
  }
  precondition(
    !kit.canCancel && secret.hasPrefix("mellow-recovery-v1:") && DeviceSetup.recognizes(secret)
      && !qr.isEmpty)
  guard case .dismissed = await kit.submit() else { fatalError("Missing acknowledgement") }
  precondition(kit.invitation() == nil)
  var replacement: String?
  if kit.page?.canChangeServer == true {
    try send("rotate")
    let update = try receive()
    replacement = update
    precondition(!DeviceSetup.recognizes(update))
    precondition(DeviceSetup.recognizes(update, serverChange: true))
    precondition(!DeviceSetup.recognizes(secret, serverChange: true))
    let changed = DeviceSetup(session: owner)
    let original = changed.page!.endpoint
    _ = await changed.submit(changeServer: true)
    precondition(changed.canScan && changed.page?.step == .serverEntry)
    _ = await changed.submit(secret)
    precondition(changed.page?.step == .serverEntry && changed.failure != nil)
    _ = await changed.submit(update)
    precondition(changed.page?.step == .serverReview && !changed.acceptsCode && changed.canCancel)
    guard case .dismissed = await changed.submit(cancel: true) else { fatalError("Missing cancel") }
    precondition(changed.page?.endpoint == original)
    _ = await changed.submit(changeServer: true)
    _ = await changed.submit(update)
    guard case .connected(nil) = await changed.submit() else {
      fatalError("Missing server confirmation")
    }
    precondition(changed.page?.endpoint != original)
  }
  let empty = try Session.openBrowser(
    directory: directory + "/replacement", storage: TestDeviceStorage())
  let restore = DeviceSetup(session: empty)
  _ = await restore.submit(secret)
  precondition(restore.canCancel && restore.page?.step == .restore)
  if let replacement {
    let source = restore.page!.endpoint
    _ = await restore.submit(changeServer: true)
    _ = await restore.submit(replacement)
    precondition(restore.page?.step == .serverReview)
    _ = await restore.submit()
    precondition(restore.page?.step == .restore && restore.page?.endpoint != source)
  }
  guard case .connected(let recovered?) = await restore.submit() else {
    fatalError("Could not recover sync")
  }
  try await seen("https://returned.test/", on: recovered)
  if replacement != nil {
    try await seen("https://pending.test/", on: recovered)
    _ = try owner.openUrl(space: "", url: "https://reconnected.test/")
  }
  await management.load()
  precondition(management.peers.count == 3 && !management.peers.contains(where: { $0.recovery }))
  try send("updated")
}
@MainActor
private func exerciseCapturePermissions() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let root = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: root)
  let capture = browser.capture
  let address = "https://lake.test:8443/path?private"
  let origin = "https://lake.test:8443/"
  browser.submit(address)
  await browser.drain()
  let page = browser.active!
  func load(_ url: String, share: Bool = true) {
    browser.commit(page, url: url, share: share)
    browser.finished(page, title: "Lake", success: true)
  }
  precondition(CapturePage(page, in: browser) == nil)
  load("http://lake.test")
  precondition(CapturePage(page, in: browser) == nil)
  load(address, share: false)
  precondition(CapturePage(page, in: browser) == nil)
  load(address)
  await browser.drain()
  let stamp = ContinuousClock.now
  var responses: [Bool] = []
  var stopped: [@MainActor () -> Void] = []
  var accessible = true
  func review(_ devices: CaptureInput = .both) {
    browser.sheet = .protections
    let site = CapturePage(page, in: browser)!
    precondition(site.origin == "https://lake.test:8443")
    precondition(capture.listen(in: browser, for: site, devices: devices, now: stamp))
    precondition(browser.sheet == nil)
  }
  func request(
    _ devices: CaptureInput = .both, principal: String = "https://lake.test:8443/",
    frame: String = "https://lake.test:8443/", delay: Duration = .seconds(1)
  ) {
    capture.request(
      in: browser, from: page, origin: principal, frame: frame, devices: devices,
      now: stamp + delay, ready: { accessible }, shutdown: { stopped.append($0) },
      reply: { responses.append($0) })
  }
  func answer(_ prompt: CapturePrompt, _ allow: Bool = true, delay: Duration = .seconds(2)) {
    capture.answer(prompt, in: browser, approve: allow, now: stamp + delay)
  }
  request()
  review(.microphone)
  request(.microphone)
  capture.touched(page, in: browser, now: stamp)
  request(.microphone, principal: "https://lake.test/")
  request(.microphone, frame: "https://other.example/")
  request(.both)
  request(.camera)
  request(.microphone, delay: .seconds(3))
  precondition(responses.count == 7 && responses.allSatisfy { !$0 })
  let waiting = capture.review!
  request(.microphone)
  let first = capture.prompt!
  precondition(first.candidate.devices == .microphone && capture.review == nil)
  precondition(
    browser.pageLink(from: page, url: address) == nil && !browser.acceptsFile(from: page))
  browser.ask(.alert, from: page, source: origin, message: "Other") { precondition($0 == nil) }
  precondition(browser.question == nil)
  request(.microphone)
  answer(first, false)
  answer(first)
  precondition(responses.count == 9 && capture.grant == nil)
  review()
  capture.dismiss(waiting)
  capture.touched(page, in: browser, now: stamp + .seconds(59))
  request(delay: .seconds(60))
  precondition(responses.count == 10 && capture.prompt == nil)
  capture.cancel()
  func ask() -> CapturePrompt {
    review()
    capture.touched(page, in: browser, now: stamp)
    request()
    return capture.prompt!
  }
  let expired = ask()
  answer(expired, delay: .seconds(31))
  let revoked = ask()
  accessible = false
  answer(revoked)
  accessible = true
  let changed = ask()
  load(address)
  answer(changed)
  let hidden = ask()
  browser.reveal = true
  answer(hidden)
  browser.reveal = false
  let shifted = ask()
  browser.inPage(page, url: address + "#section", title: nil)
  answer(shifted)
  precondition(responses.count == 15 && responses.allSatisfy { !$0 })
  precondition(!capture.busy && stopped.isEmpty)
  await browser.drain()
  let revision = root.revision()
  let accepted = ask()
  answer(accepted)
  answer(accepted)
  let grant = capture.grant!
  precondition(responses.count == 16 && responses.last == true && stopped.isEmpty)
  capture.stop(grant)
  capture.stop(grant)
  precondition(grant.stopping && stopped.count == 1 && capture.busy)
  stopped[0]()
  precondition(!capture.busy)
  answer(ask())
  let next = capture.grant!
  stopped[0]()
  browser.unloadCapture(grant)
  precondition(capture.grant === next && !page.closed && root.revision() == revision)
  browser.home()
  precondition(next.stopping && stopped.count == 2)
  browser.unloadCapture(next)
  stopped[1]()
  precondition(page.closed && !capture.busy && browser.side.item(page.tab) != nil)
  browser.dispose()
}

@MainActor
private func exerciseSidebarVisibility() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
  func open(_ name: String) throws -> Session {
    try Session.openBrowser(
      directory: directory.appendingPathComponent(name).path, storage: TestDeviceStorage())
  }
  let first = try open("first")
  let second = try open("second")
  let profile = AppleProfile { _, _ in throw CocoaError(.userCancelled) }

  profile.install(first)
  let browser = profile.browser!
  browser.wide = true
  precondition(browser.docked && !browser.sidebarVisible)
  profile.foreground = true
  precondition(browser.sidebarVisible)

  // Native fullscreen media over a docked sidebar withholds replies until exit.
  browser.submit("https://lake.test/video")
  await browser.drain()
  let page = browser.active!
  browser.commit(page, url: page.url, share: true)
  browser.finished(page, title: "Video", success: true)
  await browser.drain()
  let video = mount(page, in: browser)
  precondition(video.showing && browser.sidebarVisible)
  video.fullScreen = true
  precondition(!browser.sidebarVisible)
  video.fullScreen = false
  precondition(browser.sidebarVisible)

  let access = browser.access!
  access.open(nil, title: "Notes", from: browser)
  await browser.drain()
  let isolated = access.isolated!
  precondition(!browser.sidebarVisible)
  access.main(from: isolated)
  precondition(access.isolated == nil && browser.sidebarVisible)

  // Resigning active before closing a protected prompt never exposes the sidebar.
  access.start(title: "Secret")
  precondition(access.prompt != nil && !browser.sidebarVisible)
  profile.resigning = true
  access.close()
  precondition(access.prompt == nil && !browser.sidebarVisible)
  profile.resigning = false
  precondition(browser.sidebarVisible)

  // Replacing the installed browser retires the old window from the host.
  profile.install(second)
  precondition(!profile.showsSidebar(browser) && !browser.sidebarVisible)
  profile.browser?.dispose()
}

@MainActor
private func exerciseSidebarUpdates() throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: session)
  let space = browser.side.spaceId
  let ids = try (1...9).map {
    try session.openUrl(space: space, url: "https://example.test/\($0)").id
  }
  browser.refresh()
  let first = browser.side
  _ = try session.perform(action: .rename, selected: ids[4], value: "Middle")
  browser.refresh()
  precondition(first.rows[4].title != browser.side.rows[4].title)
  precondition(browser.side.rows == session.workspace(space: space).rows)
  try session.relocate(item: ids[2], placement: .after, anchor: ids[7])
  try session.closeTab(tab: ids[0])
  try session.relocate(item: ids[4], placement: .essentials, anchor: "")
  browser.refresh()
  let full = session.workspace(space: space)
  precondition(browser.side.rows == full.rows && browser.side.essentials == full.essentials)
  precondition(browser.pages.isEmpty)
  _ = session.workspacePatch(space: space, cursor: browser.side.cursor)
  try session.closeTab(tab: ids[6])
  browser.refresh()
  precondition(browser.side.rows == session.workspace(space: space).rows)
}
