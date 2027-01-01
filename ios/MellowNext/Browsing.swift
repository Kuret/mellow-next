import Foundation
import Observation

#if os(iOS)
  import WebKit
#endif

enum Panel: Hashable, Identifiable {
  case newFolder, createSpace, createIsolated
  case newTab(String)
  case location(String)
  case subfolder(String)
  case group(TabPickup)
  case position(TabPickup, Bool)
  case rename(RenameEditor)
  case settings, history, find, keep, sync, protections, filters, importZen, beforeImport, copyLocal
  case split(SplitSource)
  case move(TabPickup)
  case unfinished
  case confirmMove(AddressMove)
  case close(String)
  case confirmClose(CloseReview)
  case confirmLock
  var id: Panel { self }
}

final class RenameEditor: Hashable {
  let space: Bool
  let title: String
  fileprivate let ticket: RenameTicket

  fileprivate init(space: Bool, title: String, ticket: RenameTicket) {
    self.space = space
    self.title = title
    self.ticket = ticket
  }

  static func == (left: RenameEditor, right: RenameEditor) -> Bool { left === right }
  func hash(into hasher: inout Hasher) { hasher.combine(ObjectIdentifier(self)) }
}

// Held by WebKit until it dismisses a link menu. Keep the sender and browser
// out of this object. Dismissing an unused menu releases the address.
final class PageLink: Sendable {
  let owner: UUID
  let space: String
  let source: String
  let revision: String
  let document: String
  let address: String

  init(
    owner: UUID, space: String, source: String, revision: String, document: String, address: String
  ) {
    self.owner = owner
    self.space = space
    self.source = source
    self.revision = revision
    self.document = document
    self.address = address
  }
}

@MainActor
protocol PageDriver: AnyObject {
  func load(_ address: String)
  func back()
  func forward()
  func reload()
  func stop()
  func find(_ text: String, reverse: Bool)
  func active(_ visible: Bool)
  var fullScreen: Bool { get }
  func leaveFullScreen(_ completion: (@MainActor @Sendable () -> Void)?)
  func updatePlayback()
  func destroy()
  /// Open the address that was just stopped, this once.
  func openStopped(_ address: String)
}

extension PageDriver {
  func openStopped(_ address: String) {}
}

@MainActor @Observable
final class BrowserPage {
  let key = UUID()
  let document: LiveDocument?
  let tab: String
  let preview: Bool
  var url: String
  var title: String
  var committed = false
  var shareable = false
  var activeOrigin: String? {
    guard committed, !loading, failure == nil, !closed else { return nil }
    return siteOrigin(page: url)
  }
  var canReopen: Bool { committed && shareable && !loading && failure == nil && !closed }
  var captureDocument = UUID()
  var mediaSuspended = false
  var loading = true
  var back = false
  var forward = false
  var progress: Double = 0
  var edited = false
  var addressUnsaved = false
  var pendingAddresses = 0
  var needsRecovery: Bool { edited || addressUnsaved }
  var failure: String?
  /// The address of a malicious page that was not opened.
  var stopped: String?
  /// The Space whose blocking settings apply here.
  var space = ""
  /// The owner turned blocking off because this site didn't work.
  var unblocked = false
  var local = false
  var previous = false
  var closed = false
  var lastUse: UInt64 = 0
  @ObservationIgnored var dialogsLeft = 3
  @ObservationIgnored var driver: PageDriver?
  @ObservationIgnored var files = [UploadCopies]()

  init(row: Row) {
    tab = row.id
    url = row.url
    title = row.title
    preview = false
    document = LiveDocument(
      visit: Visit(id: row.id, navigationId: row.navigationId, url: row.url), title: row.title)
  }

  init(preview link: Address) {
    tab = ""
    url = link.url
    title = link.host
    preview = true
    document = nil
  }

  func stop(at address: String) {
    guard !closed else { return }
    stopped = address
    loading = false
  }

  func input() {
    guard !closed else { return }
    edited = true
    document?.userInput()
  }

  func close() {
    guard !closed else { return }
    closed = true
    driver?.destroy()
    driver = nil
    files.forEach { $0.remove() }
    files.removeAll()
  }
}

// The page can supply its own user agent. Identify the loaded system framework directly.
enum WebKitRuntime {
  #if os(iOS)
    static let current: String = {
      let framework = Bundle(for: WKWebView.self)
      return label(
        framework: framework.bundleURL.lastPathComponent,
        version: framework.object(forInfoDictionaryKey: "CFBundleVersion") as? String)
    }()
  #endif

  static func label(framework: String, version: String?) -> String {
    guard framework == "WebKit.framework", let version, version.utf8.count <= 64,
      version.first?.isNumber == true,
      version.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == ".") })
    else { return "WebKit" }
    return "WebKit build \(version)"
  }

  static func requested(_ row: Row?) -> String? {
    guard let engine = row?.requested, engine != "Inherit" && engine != "WebKit" else {
      return nil
    }
    return "Requested engine · \(engine)"
  }
}

private extension SidebarPatch {
  func applying(to old: Sidebar) -> Sidebar {
    guard !runs.isEmpty else { return fresh }
    var next = fresh
    if runs.count == 1, let run = runs.first,
      run.start == 0, run.previous == 0, Int(run.count) == old.rows.count, fresh.rows.isEmpty
    {
      next.rows = old.rows
      return next
    }
    var rows: [Row] = []
    rows.reserveCapacity(runs.reduce(fresh.rows.count) { $0 + Int($1.count) })
    var offset = 0
    for run in runs {
      let end = offset + Int(run.start) - rows.count
      rows.append(contentsOf: fresh.rows[offset..<end])
      offset = end
      let start = Int(run.previous)
      rows.append(contentsOf: old.rows[start..<(start + Int(run.count))])
    }
    rows.append(contentsOf: fresh.rows[offset...])
    next.rows = rows
    return next
  }
}

extension Sidebar {
  func item(_ id: String) -> Row? {
    essentials.first { $0.id == id } ?? rows.first { $0.id == id }
  }
  func engineInheritance(_ action: Action, target: String) -> String {
    if action == .spaceEngine { return "Use global default" }
    guard action == .tabEngine else { return "Platform default" }
    return essentials.contains { $0.id == target } ? "Use global default" : "Use Space default"
  }
  func visible(_ folded: Set<String>) -> [Row] {
    var skip: UInt32?
    return rows.filter { row in
      if let depth = skip, row.depth > depth { return false }
      skip = row.folder && folded.contains(row.id) ? row.depth : nil
      return true
    }
  }
}

extension Layout {
  func project(_ focused: String, wide: Bool) -> [String] {
    if wide && pair.tabs.contains(focused) { return pair.tabs }
    return focused.isEmpty ? [] : [focused]
  }

  var pairDivider: Region? {
    guard let id = pair.dividerId else { return nil }
    return dividers.first { $0.id == id }
  }
}

/// Visit reads for the History sheet and the Finder. A long history can take
/// a while to search, so every read runs off the main actor, one at a time.
/// A reply is shown only if no later query, Space, lock or history edit
/// replaced its request.
@MainActor @Observable
final class HistoryReader {
  private struct Key: Equatable {
    let query: String
    let space: String
    let revision: UInt64

    func accepts(_ fields: String...) -> Bool {
      let text = fields.joined(separator: "\n")
      return query.split(whereSeparator: \.isWhitespace).allSatisfy {
        text.localizedCaseInsensitiveContains($0)
      }
    }
  }

  private(set) var visits = [HistoryVisit]()
  private(set) var suggestions = [Recent]()
  private(set) var more = false
  private(set) var loading = false
  @ObservationIgnored private let page: UInt32
  @ObservationIgnored private var key: Key?
  @ObservationIgnored private var next = ""
  @ObservationIgnored private var generation: UInt64 = 0
  @ObservationIgnored private var reading: Task<Void, Never>?

  init(page: UInt32 = 50) {
    self.page = min(100, max(1, page))
  }

  func clear() {
    generation &+= 1
    key = nil
    next = ""
    visits = []
    suggestions = []
    more = false
    loading = false
  }

  func drain() async {
    while loading { await reading?.value }
  }

  /// Call again whenever the query may have changed and while the list stays
  /// open. Nothing is read unless the query, Space or history changed.
  func show(_ text: String, in browser: Browsing) {
    guard let key = changed(text, in: browser) else { return }
    let fresh = key.query != self.key?.query || key.space != self.key?.space
    // After an edit elsewhere, keep as many rows as the reader had reached.
    let wanted = fresh ? Int(page) : max(Int(page), visits.count)
    if fresh {
      // Until the reply arrives, show only the rows the new query still fits.
      visits = visits.filter { key.accepts($0.title, $0.url, $0.host) }
      more = false
    }
    self.key = key
    read(in: browser, { session in
      var entries = [HistoryVisit]()
      var before = ""
      repeat {
        let limit = UInt32(min(100, wanted - entries.count))
        let part = session.historyPage(query: key.query, before: before, limit: limit)
        entries += part.entries
        before = part.entries.isEmpty ? "" : part.next
      } while !before.isEmpty && entries.count < wanted
      return HistoryPage(entries: entries, next: before)
    }) { [weak self] result in
      self?.visits = result.entries
      self?.next = result.next
      self?.more = !result.next.isEmpty
    }
  }

  func older(in browser: Browsing) {
    guard more, !loading, let key, !browser.side.locked else { return }
    let before = next
    let limit = page
    read(in: browser, { $0.historyPage(query: key.query, before: before, limit: limit) }) {
      [weak self] result in
      guard let self else { return }
      visits += result.entries
      next = result.entries.isEmpty ? "" : result.next
      more = !next.isEmpty
    }
  }

  func suggest(_ text: String, limit: UInt32, in browser: Browsing) {
    guard let key = changed(text, in: browser) else { return }
    suggestions = suggestions.filter { key.accepts($0.title, $0.url, $0.host) }
    self.key = key
    read(in: browser, { $0.historySuggestions(query: key.query, limit: limit) }) { [weak self] result in
      self?.suggestions = result
    }
  }

  private func changed(_ text: String, in browser: Browsing) -> Key? {
    guard !browser.side.locked else {
      clear()
      return nil
    }
    let key = Key(
      query: text.trimmingCharacters(in: .whitespacesAndNewlines), space: browser.side.spaceId,
      revision: browser.session.historyRevision())
    return key == self.key ? nil : key
  }

  // Core reads cannot be cancelled. Waiting for the one in flight keeps fast
  // typing from stacking searches, and the requests in between are skipped.
  // Only an active core call needs to hold the Space's session.
  private func read<T: Sendable>(
    in browser: Browsing, _ work: @escaping @Sendable (Session) -> T,
    then: @escaping (T) -> Void
  ) {
    generation &+= 1
    let mine = generation
    let previous = reading
    loading = true
    reading = Task { [weak self, weak browser, weak session = browser.session] in
      await previous?.value
      guard self?.generation == mine else { return }
      let value = await Task.detached(priority: .userInitiated) { [weak session] in
        session.map(work)
      }.value
      guard let self, generation == mine else { return }
      guard let value, let browser, !browser.side.locked, browser.side.spaceId == key?.space else {
        clear()
        return
      }
      loading = false
      then(value)
    }
  }
}

/// One serial write stream for user commands and callbacks. The shell can
/// continue presenting frames while SQLite commits or a new page starts.
@MainActor @Observable
final class Browsing {
  let session: Session
  let access: SpaceAccess?
  @ObservationIgnored weak var linkAccess: SpaceAccess?
  @ObservationIgnored weak var host: AppleProfile?
  let protectedSpace: Bool
  let isolatedID: String?
  var separate: Bool { access == nil }

  private(set) var dataStore: UUID?
  private(set) var siteDays: UInt16 = 0
  #if os(iOS)
    @ObservationIgnored private var currentStore: WKWebsiteDataStore?

    func websiteData(for page: BrowserPage) -> WKWebsiteDataStore {
      guard !page.preview else { return .nonPersistent() }
      if let currentStore { return currentStore }
      let store = dataStore.map { WKWebsiteDataStore(forIdentifier: $0) } ?? .nonPersistent()
      currentStore = store
      return store
    }
  #endif
  @ObservationIgnored var lockWindow: (() -> Void)?
  private(set) var side: Sidebar
  private(set) var selected: String {
    didSet {
      if oldValue != selected {
        waitingForPlayer = nil
        if message == Self.addressWarning { message = nil }
        cancelRequests()
        capture.leave()
      }
    }
  }
  private(set) var layout: Layout?
  private(set) var prefs: Preferences
  private(set) var pages: [String: BrowserPage] = [:]
  private var suspendedTabs = Set<String>()

  func mediaSuspended(in id: String) -> Bool {
    pages[id]?.mediaSuspended ?? suspendedTabs.contains(id)
  }

  func toggleMedia(in id: String) {
    guard !side.locked, side.item(id)?.folder == false || recovered.contains(id) else { return }
    let suspend = !mediaSuspended(in: id)
    if !recovered.contains(id) {
      if suspend { suspendedTabs.insert(id) } else { suspendedTabs.remove(id) }
    }
    if let page = pages[id], !page.closed {
      page.mediaSuspended = suspend
      page.driver?.updatePlayback()
    }
  }
  private var copies: [String] = []
  var hasLocalEdits: Bool {
    download != nil || upload != nil || !copies.isEmpty
      || pages.values.contains { $0.needsRecovery || $0.local || ($0.committed && !$0.shareable) }
      || (access?.hasParkedEdits ?? false)
  }

  var recovered: [String] { recovered(in: side.spaceId) }

  func recovered(in space: String) -> [String] {
    copies.filter { pages[$0]?.document?.recoverySpace(session: session) == space }
  }
  var drag = TabDragSession()
  var marked = Set<String>()
  var folded = Set<String>()
  var reveal = false {
    didSet { if reveal { cancelRequests() } }
  }
  var wide = false
  var localCopy: LocalTabCopy?
  var localRequest: UUID?
  var transfer: ZenTransfer?
  var zenFiles: [URL] = []
  var zenAdding: UUID?
  var zenProblem: String?
  @ObservationIgnored weak var offeredLink: PageLink?
  let capture = SiteCapture()
  let icons = SiteIcons()
  let filters: PageFilters
  /// The one question about cookie notices, in the ordinary window.
  var askAboutCookies = false
  var question: SiteQuestion? { didSet { if question != nil { offeredLink = nil } } }
  var upload: SiteUpload? { didSet { if upload != nil { offeredLink = nil } } }
  var download: FileDownload? { didSet { if download != nil { offeredLink = nil } } }
  var pendingMoves: [AddressMove] = []
  @ObservationIgnored private var sheetGeneration: UInt64 = 0
  var sheet: Panel? {
    didSet {
      if oldValue != sheet { sheetGeneration &+= 1 }
      if oldValue == .copyLocal && sheet != .copyLocal { cancelLocalCopy() }
      if oldValue == .keep && sheet != .keep { offered = nil }
      if sheet != nil { cancelRequests() }
      if oldValue != sheet && (oldValue == .importZen || oldValue == .beforeImport) {
        cancelTransfer()
      }
    }
  }
  var message: String? {
    didSet { if message != nil { cancelRequests() } }
  }
  var preview: BrowserPage?
  var offered: IncomingLink?
  var offline = false
  private(set) var checkingSidebar = false
  @ObservationIgnored private var currentRevision: UInt64
  @ObservationIgnored private var previous: Task<Void, Never>?
  @ObservationIgnored private var pending = 0
  @ObservationIgnored private var openingTab = false
  @ObservationIgnored private var counter: UInt64 = 0
  @ObservationIgnored private var selections: [String: String] = [:]
  @ObservationIgnored private var live = true
  // The sheet can close in the background before its request finishes.
  @ObservationIgnored private var profileChanges = 0
  var changingProfile: Bool { profileChanges > 0 }

  init(session: Session, folders: PageFilters.Folders? = nil) {
    self.session = session
    filters = PageFilters(session: session, folders: folders)
    protectedSpace = session.isProtected()
    // Never fall back to WebKit's default store. Only an explicit local
    // opt-in gives a protected Space its own persistent identifier.
    let sites = try? session.prepareMobileSites(namedProfiles: true)
    dataStore = sites?.key.flatMap(UUID.init(uuidString:))
    siteDays = sites?.clearAfterDays ?? 0
    #if MELLOW_SITE_CHECK && targetEnvironment(simulator)
      // The browser UI test leaves no site data in WebKit.
      if BrowserCheck.directory != nil {
        dataStore = nil
        siteDays = 0
      }
    #endif
    isolatedID = session.isolatedId()
    access = session.isIsolated() ? nil : SpaceAccess(root: session, folders: folders)
    let prefs = session.preferences()
    self.prefs = prefs
    currentRevision = session.revision()
    let side = session.workspacePatch(space: prefs.spaceId, cursor: "").fresh
    self.side = side
    if !side.locked { pendingMoves = session.pendingAddressMoves() }
    selected = side.item(prefs.selectedTab)?.folder == false ? prefs.selectedTab : ""
    layout = session.layout(tab: selected)
    access?.primary = self
    linkAccess = access
    icons.restore(in: self)
    if sites == nil {
      message = "Couldn’t open saved site data. This session is temporary. Reopen the app to retry."
    } else if sites?.cleared == true {
      message = "Site data cleared as scheduled. Tabs and history stay."
    }
  }

  var row: Row? { side.item(selected) }
  var active: BrowserPage? { pages[selected] }
  // The editor keeps this tab ID. A peer can move the focus while it is open.
  var addressPanel: Panel { row.map { Panel.location($0.id) } ?? newTabPanel }
  // The editor keeps this Space. A peer can move this window out of it.
  var newTabPanel: Panel { .newTab(side.spaceId) }
  var panes: [String] {
    if selected.isEmpty { return [] }
    return layout?.project(selected, wide: wide) ?? [selected]
  }
  var visibleDivider: Region? {
    panes.count == 2 ? layout?.pairDivider : nil
  }
  var docked: Bool { wide && !prefs.compact }

  // A native presentation covers the other pane as well.
  var fullScreenPage: BrowserPage? {
    for id in panes {
      if let page = pages[id], page.driver?.fullScreen == true { return page }
    }
    return nil
  }

  var acceptsShortcuts: Bool {
    live && !side.locked && preview == nil && sheet == nil && download == nil
      && question == nil && upload == nil && capture.prompt == nil && message == nil
      && access?.isolated == nil && access?.child == nil && access?.prompt == nil
  }

  @ObservationIgnored private var waitingForPlayer: UUID?

  // UIKit cannot present our sheet while WebKit owns the presentation.
  // Never apply a delayed shortcut to another tab or an inactive window.
  func shortcut(_ run: @escaping @MainActor (Browsing) -> Void) {
    guard acceptsShortcuts, waitingForPlayer == nil else { return }
    guard let page = fullScreenPage, let driver = page.driver else {
      run(self)
      return
    }
    let request = UUID()
    let target = selected
    let original = active?.key
    waitingForPlayer = request
    driver.leaveFullScreen { [weak self, weak page] in
      guard let self, self.waitingForPlayer == request else { return }
      self.waitingForPlayer = nil
      guard let page, self.acceptsShortcuts, self.selected == target, self.active?.key == original,
        self.panes.contains(where: { self.pages[$0] === page }), self.fullScreenPage == nil
      else { return }
      run(self)
    }
  }

  func watchSidebar(_ enabled: Bool) {
    guard live else { return }
    session.setSidebarCheck(enabled: enabled)
    checkingSidebar = enabled && session.sidebarCheck()?.active == true
    if checkingSidebar && !docked { reveal = true }
  }

  var sidebarVisible: Bool {
    live && (reveal || docked) && !side.locked && !separate
      && (host?.showsSidebar(self) ?? true)
      && fullScreenPage == nil
      && access?.child == nil && access?.isolated == nil && access?.prompt == nil
      && sheet == nil && message == nil && preview == nil && download == nil
      && question == nil && upload == nil && !capture.busy
  }

  var timingVisible: Bool { checkingSidebar && sidebarVisible }

  // Returns whether the label can stop watching display refreshes. A reveal,
  // rotation or closing sheet can cover the label after its only draw.
  func sidebarRefreshed(_ mark: SidebarMark, visible: Bool) -> Bool {
    guard live, checkingSidebar, mark.revision == side.sequence, let ticket = mark.ticket else {
      return true
    }
    guard visible, timingVisible else { return false }
    session.sidebarDrawn(revision: mark.revision, ticket: ticket)
    return true
  }

  func write<T: Sendable>(
    onFinish: (() -> Void)? = nil, _ command: @escaping @Sendable (Session) throws -> T,
    after: @escaping (T) -> Void = { _ in }
  ) {
    guard live else { return }
    let previous = self.previous
    let session = self.session
    pending += 1
    self.previous = Task { [weak self] in
      await previous?.value
      guard let self, self.live else { return }
      let result = await Task.detached(priority: .userInitiated) { Result { try command(session) } }
        .value
      guard live else { return }
      pending -= 1
      onFinish?()
      switch result {
      case .success(let value): after(value)
      case .failure(let error as LabError): message = error.userMessage
      case .failure: message = "Couldn’t save this change. Try again."
      }
      refresh()
    }
  }

  func drain() async {
    while live && pending > 0 { await previous?.value }
    refresh()
  }

  func readyToSwitch() async -> Bool {
    guard let access, !separate, live else { return false }
    await drain()
    await access.drainParked()
    return live && !side.locked && access.child == nil && access.isolated == nil
      && preview == nil && !hasLocalEdits
  }

  func switchProfile() async throws -> Session {
    guard await readyToSwitch() else { throw CocoaError(.userCancelled) }
    let source = session
    return try await Task.detached(priority: .userInitiated) {
      try source.switchProfile()
    }.value
  }

  /// Covers the whole change, including replacement of this window.
  func holdLinks(_ change: @MainActor () async -> Void) async {
    profileChanges += 1
    defer { profileChanges -= 1 }
    await change()
  }

  func changeProfile(_ connected: @MainActor (Session) -> Void) async {
    await holdLinks {
      do {
        let session = try await switchProfile()
        sheet = nil
        connected(session)
      } catch {
        sheet = nil
        message = "Couldn’t open the other profile. Try again."
      }
    }
  }

  func previousPage(_ id: String) -> String? {
    recovered.last { key in
      guard let page = pages[key] else { return false }
      return page.previous && page.tab == id && page.failure == nil && !page.closed
    }
  }

  func refresh() {
    guard live, pending == 0 else { return }
    let revision = session.revision()
    guard revision != currentRevision else { return }
    currentRevision = revision
    let visible = Set(panes)
    let neighbor = visible.count == 2 && fullScreenPage == nil
      ? visible.first(where: { $0 != selected }) : nil
    var follow = Set<String>()
    for (id, page) in pages where !page.local {
      let change = page.document?.change(session: session)
      switch change {
      case .retire, .preserve:
        if visible.contains(id), page.failure == nil, page.document?.shouldFollow() == true {
          follow.insert(id)
        }
        if change == .retire {
          guard visible.contains(id), page.failure == nil, page.document?.wasReplaced() == true
          else {
            drop(id)
            continue
          }
          page.previous = true
        }
        cancelRequests(from: page)
        capture.leave(page)
        if downloadNeeds(page) { dismissDownload() }
        // A recovery copy can stay in the selected pane. Native full screen
        // would keep covering the window and the notice about this change.
        page.driver?.leaveFullScreen(nil)
        pages[id] = nil
        let key = page.key.uuidString
        page.local = true
        pages[key] = page
        copies.append(key)
        if page.previous || follow.contains(id) {
          message =
            page.previous
            ? "This tab changed while you were offline. Your previous page is in Recovered on this device."
            : "Your edits are in Recovered on this device."
          continue
        }
        if let source = page.document?.recoverySpace(session: session), selections[source] == id {
          selections[source] = key
        }
        if selected == id { selected = key }
        message = "Your edits are in Recovered on this device."
      default: break
      }
    }
    let locked = side.locked
    update(neighbor: neighbor, following: follow.contains(selected))
    if side.locked {
      clear()
      filters.lock()
    } else {
      if locked { icons.restore(in: self) }
      for key in panes where follow.contains(key) { stage(key, following: true) }
      if locked || !pendingMoves.isEmpty {
        pendingMoves = session.pendingAddressMoves()
      }
    }
  }

  private func update(neighbor: String? = nil, following: Bool = false) {
    let space = side.spaceId
    let page = following || active?.local == false ? selected : nil
    side = session.pageWorkspacePatch(space: space, cursor: side.cursor, page: page).applying(to: side)
    if !side.locked && space != side.spaceId {
      resetSelection()
      if page != nil && row != nil { persist() }
    } else {
      pruneSelection()
    }
    if side.item(selected) == nil && !recovered.contains(selected) {
      // Keep the visible page as it is. Calling select would also stage
      // any previously hidden page in the new pair.
      if let neighbor, side.item(neighbor)?.folder == false, session.currentVisit(tab: selected) == nil {
        selected = neighbor
        counter &+= 1
        pages[neighbor]?.lastUse = counter
        persist()
      } else {
        selected = ""
      }
    }
    let next = session.visibleLayout(
      tab: selected, grid: layout?.gridId ?? "", showing: layout?.pair.tabs ?? [])
    if layout?.gridId != next?.gridId || layout?.revision != next?.revision
      || layout?.pair.tabs.contains(selected) != true
    {
      layout = next
    }
  }

  func edit(_ action: Action, _ id: String, _ value: String = "") {
    if action == .rename {
      rename(space: false, target: id, title: value)
    } else {
      write { try $0.perform(action: action, selected: id, value: value) }
    }
  }

  func moveRelative(_ action: Action, _ row: Row, in space: String) {
    let item = row.id
    let position = row.positionId
    write { try $0.moveRelative(action: action, item: item, position: position, sourceSpace: space) }
  }

  func openRename(space: Bool, target: String) {
    guard let ticket = renameTicket(space: space, target: target) else { return }
    // The last rendered sidebar can predate an edit already in the session.
    let current = session.workspace(space: side.spaceId)
    let title: String?
    if space {
      title = target == current.spaceId
        ? current.spaceName : current.spaces.first { $0.id == target }?.name
    } else {
      title = current.item(target)?.title
    }
    guard let title else {
      refresh()
      return
    }
    sheet = .rename(RenameEditor(space: space, title: title, ticket: ticket))
  }

  func submitRename(_ editor: RenameEditor, title: String) {
    guard sheet == .rename(editor) else { return }
    saveRename(editor.ticket, title: title)
    sheet = nil
  }

  func rename(space: Bool, target: String, title: String) {
    guard let ticket = renameTicket(space: space, target: target) else { return }
    saveRename(ticket, title: title)
  }

  private func renameTicket(space: Bool, target: String) -> RenameTicket? {
    guard live else { return nil }
    do {
      return try session.beginRename(space: space, target: target)
    } catch {
      message = (error as? LabError)?.userMessage ?? "Couldn’t save this change. Try again."
      refresh()
      return nil
    }
  }

  private func saveRename(_ ticket: RenameTicket, title: String) {
    write { _ in try ticket.save(title: title) }
  }

  private func persist() {
    prefs.spaceId = side.spaceId
    prefs.selectedTab = recovered.contains(selected) ? "" : selected
    let value = prefs
    write { try $0.savePreferences(prefs: value) }
  }

  func settings(_ change: (inout Preferences) -> Void) {
    let history = prefs.rememberHistory
    change(&prefs)
    if !prefs.rememberHistory { icons.clear() }
    persist()
    if !history && prefs.rememberHistory { icons.restore(in: self, after: previous) }
  }

  func clearHistory() {
    icons.clear()
    write { try $0.clearHistory() }
  }

  func home() {
    resetSelection()
    reveal = false
    sheet = nil
    selected = ""
    layout = nil
    persist()
  }

  func choose(_ space: String) {
    guard space != side.spaceId else { return }
    capture.leave()
    resetSelection()
    selections[side.spaceId] = selected
    side = session.workspacePatch(space: space, cursor: "").fresh
    let id = selections[side.spaceId] ?? ""
    selected = (side.item(id)?.folder == false || recovered.contains(id)) ? id : ""
    layout = session.layout(tab: selected)
    // An Essential can become visible here without going through select.
    active?.document?.viewedIn(session: session, space: side.spaceId)
    persist()
  }

  func select(_ id: String, keepingPair: Bool = false) {
    guard side.item(id)?.folder == false || recovered.contains(id) else { return }
    let keep = keepingPair && panes.contains(id)
    resetSelection()
    reveal = false
    sheet = nil
    selected = id
    if !keep { layout = session.layout(tab: id) }
    for key in panes { stage(key) }
    trim(8)
    persist()
  }

  private func stage(_ key: String, following: Bool = false) {
    if pages[key] == nil, let row = side.item(key), !row.folder, webAddress(url: row.url) != nil {
      let page = BrowserPage(row: row)
      page.mediaSuspended = suspendedTabs.contains(key)
      if following { page.document?.followPeer() }
      pages[key] = page
    }
    pages[key]?.document?.viewedIn(session: session, space: side.spaceId)
    pages[key]?.space = side.spaceId
    counter &+= 1
    pages[key]?.lastUse = counter
  }

  /// Replaces `tab` only while it is still selected and open. Otherwise the
  /// address opens in a new tab, so a neighbor keeps its page and draft.
  /// A New tab editor passes its own Space. The new tab opens and shows
  /// there, even after a peer has moved the selected page and this window.
  func submit(_ input: String, in tab: String? = nil, space origin: String? = nil) {
    guard let dest = address(input: input, provider: prefs.search) else {
      message = "Enter a web address or search term."
      return
    }
    let space = origin ?? side.spaceId
    let row = self.row.flatMap { row in
      row.id == tab && session.currentVisit(tab: row.id) != nil ? row : nil
    }
    // Keep the editor open until the write succeeds. A peer can close the
    // tab or remove its Space even between the last refresh and this save.
    let editor = origin == nil && tab == nil ? nil : sheet
    let generation = sheetGeneration
    if editor != nil && openingTab { return }
    reveal = false
    if row != nil, let page = active, page.failure == nil, let driver = page.driver {
      sheet = nil
      page.document?.localAction()
      driver.load(dest.url)
      return
    }
    if editor == nil { sheet = nil } else { openingTab = true }
    write(onFinish: { [weak self] in
      if editor != nil { self?.openingTab = false }
    }, { core in
      if let row {
        return try core.navigate(tab: row.id, expected: row.navigationId, url: dest.url)
      }
      return try core.openUrl(space: space, url: dest.url)
    }) { [weak self] visit in
      guard let self else { return }
      if let row { drop(row.id) }
      if let editor {
        guard sheet == editor && generation == sheetGeneration else {
          // The address is saved. Load it if its pane is still visible, but
          // leave the current focus and any newer panel alone.
          if let row {
            update()
            if panes.contains(row.id) { stage(row.id) }
          }
          return
        }
        sheet = nil
      }
      if origin != nil { choose(space) }
      show(visit, in: space)
    }
  }

  private func show(_ visit: Visit, in space: String) {
    update()
    if space == side.spaceId { select(visit.id) }
  }

  private func sourceForLink(_ page: BrowserPage) -> Row? {
    guard live, fullScreenPage == nil, page === active, !page.closed, page.committed,
      page.failure == nil, !page.preview,
      !page.local, !side.locked, !reveal, preview == nil, sheet == nil, message == nil,
      upload == nil, question == nil, download == nil, capture.prompt == nil,
      access?.isolated == nil,
      access?.child == nil, access?.prompt == nil, let row, row.id == page.tab,
      session.currentVisit(tab: page.tab)?.navigationId == row.navigationId
    else { return nil }
    return row
  }

  func pageLink(from page: BrowserPage, url: String, menu: Bool = true) -> PageLink? {
    offeredLink = nil
    guard !menu || !separate, let row = sourceForLink(page), let address = webAddress(url: url)
    else { return nil }
    let link = PageLink(
      owner: page.key, space: side.spaceId, source: row.id, revision: row.navigationId,
      document: page.url, address: address.url)
    offeredLink = link
    return link
  }

  private func take(_ link: PageLink) -> Bool {
    guard offeredLink === link else { return false }
    offeredLink = nil
    guard let page = active, page.key == link.owner, page.url == link.document,
      link.space == side.spaceId, sourceForLink(page)?.navigationId == link.revision
    else { return false }
    return true
  }

  func copyAddress(_ link: PageLink) -> String? {
    guard !separate && take(link) else { return nil }
    return link.address
  }

  func follow(_ link: PageLink, background: Bool = false) {
    guard take(link) else { return }
    write({ core in
      try core.openPageLink(
        space: link.space, source: link.source, revision: link.revision,
        link: link.address, engine: "Inherit")
    }) { [weak self] visit in
      guard let self, !background, let page = active, page.key == link.owner,
        page.url == link.document, side.spaceId == link.space,
        sourceForLink(page)?.navigationId == link.revision
      else { return }
      show(visit, in: link.space)
    }
  }

  func reopenAddress(_ id: String) {
    guard recovered.contains(id), let page = pages[id], page.canReopen,
      let document = page.document
    else { return }
    let space = side.spaceId
    let url = page.url
    write({ try document.reopenAddress(session: $0, space: space, expected: url) }) {
      [weak self] visit in self?.show(visit, in: space)
    }
  }

  func resolveEdit(_ choice: EditReview, useMine: Bool) {
    guard live, sheet == .sync || sheet == .history, !side.locked, side.spaceId == choice.space
    else { return }
    sheet = nil
    write({ core in
      do {
        try core.resolveEdit(choice: choice, useMine: useMine)
        return true
      } catch LabError.Changed {
        return false
      }
    }) { [weak self] applied in
      guard let self, !side.locked, side.spaceId == choice.space else { return }
      if applied {
        message = useMine ? "Your change is ready to sync." : "Kept the current version."
      } else {
        message = "This choice is out of date. Open Sync to review the latest changes."
      }
    }
  }

  func restore(token: String? = nil) {
    let space = side.spaceId
    write({ core in
      if let token { return try core.restoreTab(space: space, token: token) }
      return try core.reopen(space: space)
    }) { [weak self] visit in self?.show(visit, in: space) }
  }

  func newSpace(_ title: String) {
    write({ try $0.createSpace(title: title) }) { [weak self] space in self?.choose(space) }
  }

  func commit(_ page: BrowserPage, url: String, share: Bool) {
    guard !page.closed, let dest = webAddress(url: url) else { return }
    cancelRequests(from: page)
    capture.leave(page)
    page.captureDocument = UUID()
    if page.url.split(separator: "#").first != dest.url.split(separator: "#").first {
      page.edited = false
    }
    page.url = dest.url
    page.committed = true
    page.shareable = share
    guard let document = page.document else { return }
    if page.local {
      document.recoveredCommit(url: dest.url, share: share)
      return
    }
    // An input message can arrive while this commit is queued. The commit
    // clears the previous document's dirty bit. Reapply the current one's
    // before refresh can act on a peer's close or navigation.
    let token = page.captureDocument
    page.pendingAddresses += 1
    write({ core in
      document.commit(session: core, url: dest.url, share: share)
      return document.addressUnsaved()
    }) { [weak self, weak page] unsaved in
      guard let page, !page.closed else { return }
      if page.captureDocument == token, page.edited { document.userInput() }
      self?.savedAddress(page, unsaved: unsaved)
    }
  }

  private static let addressWarning = "Couldn’t save the new address. Copy it before closing this page."

  private func savedAddress(_ page: BrowserPage, unsaved: Bool) {
    page.pendingAddresses -= 1
    guard page.pendingAddresses == 0, !page.local else { return }
    let previous = page.addressUnsaved
    page.addressUnsaved = unsaved
    guard page === active, unsaved != previous else { return }
    if unsaved { message = Self.addressWarning }
    else if message == Self.addressWarning { message = nil }
  }

  /// Only the driver that verified the current top-level document may call this.
  func inPage(_ page: BrowserPage, url: String, title: String?) {
    guard !page.closed, page.committed, page.failure == nil, let dest = webAddress(url: url),
      sameWebOrigin(first: page.url, second: dest.url)
    else { return }
    let changed = page.url != dest.url
    let label = title.flatMap { $0.isEmpty ? nil : $0 }
    guard changed || (label != nil && label != page.title) else { return }
    if changed { cancelRequests(from: page) }
    page.url = dest.url
    if let label { page.title = label }
    guard let document = page.document else { return }
    let canShare = page.shareable
    if page.local {
      if changed { document.recoveredCommit(url: dest.url, share: canShare) }
      return
    }
    let finished = !page.loading
    if changed { page.pendingAddresses += 1 }
    write({ core in
      if changed { document.historyChanged(session: core, url: dest.url, share: canShare) }
      if let label, canShare { document.title(session: core, url: dest.url, title: label) }
      if changed && finished { document.finish(session: core, success: true) }
      return changed && document.addressUnsaved()
    }) { [weak self, weak page] unsaved in
      guard changed, let page, !page.closed else { return }
      self?.savedAddress(page, unsaved: unsaved)
    }
  }

  func finished(_ page: BrowserPage, title: String?, success: Bool) {
    guard !page.closed else { return }
    page.loading = false
    if !success { cancelRequests(from: page) }
    page.shareable = page.shareable && success
    if let title, !title.isEmpty { page.title = title }
    guard !page.local, page.committed, let document = page.document else { return }
    let url = page.url
    write { core in
      if success, let title { document.title(session: core, url: url, title: title) }
      document.finish(session: core, success: success)
    }
  }

  func reviewClose(_ pickup: TabPickup) {
    guard pickup.picks.count > 1, pickup.current(in: side), sheet == nil else { return }
    write({ try $0.reviewClose(space: pickup.space, picks: pickup.picks) }) { [weak self] review in
      // A changed split does not change which tabs are selected.
      guard let self, sheet == nil, pickup.current(in: side),
        selectionPickup?.picks.elementsEqual(
          pickup.picks, by: { $0.id == $1.id && $0.positionId == $1.positionId }) == true
      else { return }
      sheet = .confirmClose(review)
    }
  }

  private func closingVisit(_ id: String) -> LiveDocument? {
    guard !separate, let page = pages[id], page.committed, page.shareable,
      !page.closed, !page.local, page.failure == nil else { return nil }
    return page.document
  }

  func closeSelection(_ review: CloseReview) {
    guard sheet == .confirmClose(review), !side.locked, review.space == side.spaceId else { return }
    sheet = nil
    let documents = review.picks.compactMap { closingVisit($0.id) }
    write({ core in
      for document in documents { document.finish(session: core, success: true) }
      try core.closeSelected(review: review)
    }) { [weak self] in
      guard let self, side.spaceId == review.space else { return }
      resetSelection()
      refresh()
      persist()
    }
  }

  func close(_ id: String, confirmed: Bool = false) {
    if !confirmed, pages[id]?.needsRecovery == true {
      sheet = .close(id)
      return
    }
    if recovered.contains(id) {
      drop(id)
      if selected == id { home() }
    } else {
      let document = closingVisit(id)
      write({ core in
        document?.finish(session: core, success: true)
        try core.closeTab(tab: id)
      }) { [weak self] in self?.drop(id) }
    }
  }

  private func drop(_ id: String) {
    if let page = pages[id] {
      if downloadNeeds(page) { dismissDownload() }
      cancelRequests(from: page)
      capture.closed(page)
    }
    pages.removeValue(forKey: id)?.close()
    copies.removeAll { $0 == id }
  }

  func unloadCapture(_ grant: CaptureGrant) {
    guard capture.grant === grant,
      let id = pages.first(where: { $0.value.key == grant.page.owner })?.key
    else { return }
    let local = pages[id]?.local == true
    drop(id)
    if selected == id && local { home() }
  }

  func retry(_ id: String) {
    guard let page = pages[id], !page.local, page.failure != nil || page.stopped != nil
    else { return }
    drop(id)
    select(id)
  }

  func trim(_ limit: Int, parked: Bool = false) {
    let idle = pages.filter {
      (parked || !panes.contains($0.key)) && !downloadNeeds($0.value)
        && !$0.value.needsRecovery && $0.value.pendingAddresses == 0
        && (!$0.value.local || $0.value.previous)
        && (!$0.value.committed || $0.value.shareable)
    }
    .sorted { $0.value.lastUse < $1.value.lastUse }
    for (key, _) in idle.prefix(max(pages.count - limit, 0)) { drop(key) }
  }

  func incoming(_ url: String) {
    guard live, !protectedSpace, !side.locked, let link = webAddress(url: url) else { return }
    cancelRequests()
    dismissDownload()
    sheet = nil
    offered = nil
    capture.leave()
    linkAccess?.close()
    waitingForPlayer = nil
    preview?.close()
    preview = BrowserPage(preview: link)
    preview?.space = side.spaceId
    for page in pages.values { page.driver?.active(false) }
  }

  /// SwiftUI can mount a new view during a rotation or scene transition.
  /// Use the same rule then as on return from Preview or the background.
  func canPresent(_ page: BrowserPage, foreground: Bool) -> Bool {
    guard foreground, live, !side.locked, !page.closed, page.failure == nil else { return false }
    if let preview { return preview === page }
    return panes.contains { pages[$0] === page }
  }

  func present(_ foreground: Bool) {
    if !foreground { waitingForPlayer = nil }
    if let preview { preview.driver?.active(canPresent(preview, foreground: foreground)) }
    for page in pages.values {
      page.driver?.active(canPresent(page, foreground: foreground))
    }
  }

  /// Ends Preview in a window that cannot show its panes: before a lock,
  /// in the background, or when its Space is left.
  func closePreview() {
    preview?.close()
    preview = nil
  }

  /// A Preview can end while the scene is inactive. Its panes then wait for
  /// the scene to become active, like any other mount.
  func dismissPreview(keep: Bool = false, foreground: Bool) {
    guard let page = preview else { return }
    let canKeep = page.canReopen
    closePreview()
    present(foreground)
    if keep && canKeep, let link = webAddress(url: page.url) {
      offered = IncomingLink(link, in: self)
      sheet = .keep
    }
  }

  func openKeptLink(_ url: String, space: String, folder: String) {
    write({ try $0.openInFolder(space: space, folder: folder, url: url) }) { [weak self] visit in
      guard let self else { return }
      choose(space)
      show(visit, in: space)
    }
  }

  func chooseSiteInterval(_ days: UInt16) {
    guard live, !side.locked, let owner = dataStore, [0, 1, 7, 30].contains(days) else { return }
    write({ core in
      try core.setMobileSiteInterval(expected: owner.uuidString, days: days)
    }) { [weak self] _ in
      guard let self, self.dataStore == owner else { return }
      self.siteDays = days
    }
  }

  func resetSites() {
    guard live, !side.locked else { return }
    guard let previous = dataStore else {
      clear()
      persist()
      return
    }
    replaceSiteStore(previous, remember: true)
  }

  func keepSitesAfterLock(_ remember: Bool) {
    guard live, protectedSpace, !side.locked, remember != (dataStore != nil) else { return }
    replaceSiteStore(dataStore, remember: remember)
  }

  private func replaceSiteStore(_ previous: UUID?, remember: Bool) {
    write({ core in
      try core.changeMobileSites(expected: previous?.uuidString, remember: remember)
    }) { [weak self] key in
      guard let self, self.dataStore == previous else { return }
      self.clear()
      self.dataStore = key.flatMap(UUID.init(uuidString:))
      if self.dataStore == nil { self.siteDays = 0 }
      self.persist()
    }
  }

  // Destruction of the previous web view may lag behind the new sidebar
  // frame. The encrypted journal retains failed deletions for next launch.
  func clearRetiredSites(_ erase: (UUID) async throws -> Void) async {
    guard live, !side.locked else { return }
    let active = dataStore
    do {
      for key in try session.retiredMobileSites() {
        guard live, !Task.isCancelled, dataStore == active, let old = UUID(uuidString: key),
          old != active
        else { return }
        try await erase(old)
        try session.finishMobileReset(retired: key)
      }
    } catch {
      if live && !Task.isCancelled && !side.locked {
        message = "Site data is no longer in use. Reopen the app to finish removing it."
      }
    }
  }

  #if os(iOS)
    func clearOldWebKitStores() async {
      await clearRetiredSites { old in try await Self.removeWebKitStore(old) }
    }

    // Removing only the identifier can leave persistent cookies. Release
    // this store before asking WebKit to remove its identifier.
    private static func purgeWebKitStore(_ old: UUID) async throws {
      let store = WKWebsiteDataStore(forIdentifier: old)
      guard store.isPersistent, store.identifier == old else { throw CocoaError(.fileWriteUnknown) }
      await store.removeData(ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), modifiedSince: .distantPast)
    }

    static func removeWebKitStore(_ old: UUID) async throws {
      // Start WebKit on the main actor before its first store listing.
      _ = WKWebsiteDataStore.nonPersistent()
      // Opening a missing UUID would recreate an already deleted store.
      guard await WKWebsiteDataStore.allDataStoreIdentifiers.contains(old) else { return }
      try Task.checkCancellation()
      try await purgeWebKitStore(old)
      let deadline = ContinuousClock.now + .seconds(30)
      while true {
        try Task.checkCancellation()
        do {
          try await WKWebsiteDataStore.remove(forIdentifier: old)
          return
        } catch {
          guard await WKWebsiteDataStore.allDataStoreIdentifiers.contains(old) else { return }
          if ContinuousClock.now >= deadline { throw error }
        }
        try await Task.sleep(for: .milliseconds(300))
      }
    }
  #endif

  private func clear() {
    if checkingSidebar {
      checkingSidebar = false
      session.setSidebarCheck(enabled: false)
    }
    icons.clear()
    resetSelection()
    cancelRequests()
    dismissDownload()
    sheet = nil
    reveal = false
    closePreview()
    offered = nil
    for page in pages.values {
      capture.closed(page)
      page.close()
    }
    pages = [:]
    #if os(iOS)
      currentStore = nil
    #endif
    suspendedTabs.removeAll()
    copies = []
    pendingMoves = []
    selected = ""
    layout = nil
    message = nil
    selections = [:]
    folded = []
  }

  func input() {
    if live && protectedSpace && !session.protectedInput() { lockWindow?() }
  }

  /// For the Lock Space buttons and shortcut. Automatic locks call
  /// SpaceAccess directly and also end this confirmation.
  func requestLock() {
    guard live, separate, let access = linkAccess, access.current === self else { return }
    if hasLocalEdits {
      sheet = .confirmLock
    } else {
      access.lock(self)
    }
  }

  func confirmLock() {
    guard live, sheet == .confirmLock else { return }
    sheet = nil
    linkAccess?.lock(self)
  }

  func hide(confirmed: Bool = false) {
    if separate {
      lockWindow?()
      return
    }
    guard confirmed else { return }
    access?.dispose()
    clear()
    write { try $0.lock() }
  }

  func resume() {
    write { try $0.unlock() }
  }

  /// Save a blocking choice, then reload the page it was made for. New
  /// documents in other tabs use it too.
  func changeFilters(
    reload page: BrowserPage? = nil, _ edit: @escaping @Sendable (Session) throws -> Void
  ) {
    let space = page?.space ?? side.spaceId
    write(edit) { [weak self, weak page] in
      guard let self else { return }
      Task {
        _ = await self.filters.prepare(space)
        self.filters.changed()
        if let page, !page.closed { page.driver?.reload() }
      }
    }
  }

  /// `exact` is a choice for this host only. Otherwise it covers the site.
  func block(_ on: Bool, on page: BrowserPage, exact: Bool) {
    let (space, url) = (page.space, page.url)
    guard !page.closed, let current = filters.page(space, url: url) else { return }
    let settings = filters.settings(space)
    let general = settings.map { $0.spaceEnabled ?? $0.enabled } ?? true
    let edits = SiteChoice.edits(current, general: general, exact: exact, on: on)
    changeFilters(reload: page) { core in
      for edit in edits {
        try core.setSiteFiltering(space: space, url: url, exact: edit.exact, on: edit.on)
      }
    }
  }

  /// Get the rules ready once the window is on screen, and ask the one
  /// question about cookie notices when nothing else is in the way.
  func startFilters() async {
    guard await filters.prepare(side.spaceId), live, !side.locked else { return }
    #if os(iOS)
      _ = await filters.lists(side.spaceId)
    #endif
    #if MELLOW_SITE_CHECK && targetEnvironment(simulator)
      // The browser UI test can't answer a question it doesn't expect.
      if BrowserCheck.directory != nil { return }
    #endif
    guard !separate, acceptsShortcuts,
      filters.settings(side.spaceId)?.offerCookieLists == true
    else { return }
    askAboutCookies = true
  }

  /// Back to the page that was on screen before the dangerous one.
  func leaveStopped(_ page: BrowserPage) {
    guard page.stopped != nil else { return }
    page.stopped = nil
    if preview === page {
      if !page.committed { closePreview() }
    } else if !page.committed, active === page {
      home()
    }
  }

  func answerCookies(hide: Bool) {
    askAboutCookies = false
    changeFilters { try $0.answerCookieLists(hide: hide) }
  }

  func dispose() {
    live = false
    filters.close()
    access?.dispose()
    clear()
    lockWindow = nil
    if protectedSpace {
      try? session.lock()
      update()
      prefs = session.preferences()
    }
  }
}
