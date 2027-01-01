import Foundation
import Observation

@MainActor @Observable
final class PasswordRequest {
  let entry: ProtectedEntry?
  var password = ""
  var first: String?
  var rememberSites = false
  var error: String?
  var ticket: String?

  private(set) var title: String
  private(set) var snapshots: [URL]
  private(set) var link: Address?

  init(
    entry: ProtectedEntry?, title: String = "", snapshots: [URL] = [], link: Address? = nil
  ) {
    self.entry = entry
    self.title = title
    self.snapshots = snapshots
    self.link = link
  }

  func clear() {
    title = ""
    snapshots = []
    link = nil
    password = ""
    first = nil
    rememberSites = false
    ticket = nil
    error = nil
  }

  func take() -> String? {
    guard ticket == nil else { return nil }
    error = nil
    let value = password
    password = ""
    if entry != nil { return value }
    if let previous = first {
      first = nil
      if previous == value { return previous }
      rememberSites = false
      error = "The passwords don’t match. Enter a new password."
    } else if value.unicodeScalars.count < 15
      || value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    {
      error = "Choose a password of 15 to 256 characters."
    } else {
      rememberSites = false
      first = value
    }
    return nil
  }
}

/// Keep each entered session and its local pages under the same window.
/// A cancelled password task cannot populate or reopen a later view.
@MainActor @Observable
final class SpaceAccess {
  private let root: Session
  private let folders: PageFilters.Folders?
  @ObservationIgnored weak var primary: Browsing?
  private(set) var prompt: PasswordRequest? {
    didSet { if prompt != nil { primary?.capture.leave() } }
  }
  private(set) var child: Browsing? {
    didSet { if child != nil { primary?.capture.leave() } }
  }
  private(set) var isolated: Browsing? {
    didSet { if isolated != nil { primary?.capture.leave() } }
  }
  @ObservationIgnored private var parked = [String: Browsing]()
  private var entered = Set<String>()
  var current: Browsing? { child ?? isolated ?? primary }
  var spaces: [SpaceChoice] { root.openSpaces(partitions: Array(entered)) }

  // Incoming-link reviews can read a folder list without adding a Space to the strip.
  private func enteredSpace(_ window: Browsing) -> Browsing {
    if let id = window.session.partitionId() { entered.insert(id) }
    return window
  }

  func choose(_ id: String, from source: Browsing) {
    guard source === current, prompt == nil, !source.side.locked,
      source.preview == nil, source.sheet == nil, let primary,
      let choice = spaces.first(where: { $0.id == id })
    else { return }
    let destination: Browsing
    if choice.kind == .ordinary {
      destination = primary
    } else {
      guard let target = parked[id], !target.session.sidebar().locked,
        !target.protectedSpace || target.session.protectedInput()
      else { return }
      destination = target
    }
    request = nil
    if source !== destination {
      let reveal = source.reveal
      source.cancelRequests()
      source.dismissDownload()
      source.resetSelection()
      source.reveal = false
      source.offered = nil
      child = destination.protectedSpace ? destination : nil
      isolated = destination.isolatedID == nil ? nil : destination
      destination.refresh()
      destination.reveal = reveal
    }
    if choice.kind == .ordinary { destination.choose(id) }
  }

  func main(from source: Browsing) {
    guard source === current, let primary else { return }
    source.sheet = nil
    choose(primary.side.spaceId, from: source)
  }

  func lock(_ window: Browsing) {
    guard let id = window.session.partitionId(), parked[id] === window else { return }
    if window === child { child = nil }
    if window === isolated { isolated = nil }
    entered.remove(id)
    parked[id] = nil
    window.dispose()
    if !window.protectedSpace { try? window.session.lock() }
  }

  var hasParkedEdits: Bool { parked.values.contains { $0.hasLocalEdits } }

  func drainParked() async {
    for profile in Array(parked.values) { await profile.drain() }
  }
  @ObservationIgnored private var request: UUID?

  init(root: Session, folders: PageFilters.Folders? = nil) {
    self.root = root
    self.folders = folders
  }

  func start(_ entry: ProtectedEntry? = nil, title: String = "", snapshots: [URL] = []) {
    guard prompt == nil, child == nil, isolated == nil, !root.sidebar().locked else { return }
    request = nil
    if let entry, let known = parked[entry.id], known.protectedSpace,
      known.session.protectedInput()
    {
      known.refresh()
      child = enteredSpace(known)
      if !snapshots.isEmpty { known.reviewZen(snapshots) }
      return
    }
    prompt = PasswordRequest(entry: entry, title: title, snapshots: snapshots)
  }

  func open(_ id: String?, title: String, from parent: Browsing) {
    guard parent.session === root, prompt == nil, child == nil, isolated == nil,
      !parent.side.locked, parent.preview == nil
    else { return }
    parent.cancelRequests()
    parent.dismissDownload()
    parent.sheet = nil
    parent.reveal = false
    request = nil
    if let id, let known = parked[id], !known.protectedSpace {
      known.refresh()
      if !known.side.locked { isolated = enteredSpace(known) }
      return
    }
    let intent = UUID()
    request = intent
    parent.write({ core in
      if let id { return try core.openIsolated(space: id) }
      return try core.createIsolated(title: title)
    }) { [weak self] session in
      guard let self, request == intent, let id = session.isolatedId(), !session.sidebar().locked
      else { return }
      request = nil
      isolated = enteredSpace(park(session, id: id))
    }
  }

  private func park(_ session: Session, id: String) -> Browsing {
    let window = Browsing(session: session, folders: folders)
    window.lockWindow = { [weak self, weak window] in
      guard let self, let window else { return }
      if window.protectedSpace { lock(window) } else if window === isolated { leave() }
    }
    window.linkAccess = self
    parked[id] = window
    return window
  }

  func acceptsLink(from source: Browsing) -> Bool {
    guard let primary, primary.session === root, primary.access === self,
      prompt == nil, child == nil, request == nil, !root.sidebar().locked,
      source === (isolated ?? primary), !source.side.locked,
      source.preview == nil, source.sheet == .keep, source.offered != nil
    else { return false }
    return true
  }

  // A parked window owns the session lease and any live, unsaved pages.
  // Inspect its folders without changing the displayed window.
  func reviewIsolated(_ id: String, from source: Browsing) async -> Browsing? {
    guard acceptsLink(from: source), let offer = source.offered else { return nil }
    if let window = parked[id] {
      guard !window.protectedSpace else { return nil }
      window.refresh()
      return window.side.locked ? nil : window
    }
    let parent = root
    let session = await Task.detached(priority: .userInitiated) {
      try? parent.openIsolated(space: id)
    }.value
    guard !Task.isCancelled, let session, session.isolatedId() == id, !session.sidebar().locked,
      source.offered === offer, acceptsLink(from: source)
    else { return nil }
    return park(session, id: id)
  }

  func reviewProtected(_ link: Address, in entry: ProtectedEntry, from source: Browsing) {
    guard acceptsLink(from: source), source.offered?.link == link else { return }
    source.sheet = nil
    source.reveal = false
    source.offered = nil
    if let known = parked[entry.id], known.protectedSpace, known.session.protectedActive() {
      known.refresh()
      child = enteredSpace(known)
      known.offered = IncomingLink(link, in: known, protectedLabel: entry.label)
      known.sheet = .keep
      return
    }
    prompt = PasswordRequest(entry: entry, link: link)
  }

  func activate(_ destination: Browsing, from source: Browsing) -> Bool {
    guard acceptsLink(from: source), !destination.session.sidebar().locked else { return false }
    if let id = destination.isolatedID {
      guard parked[id] === destination else { return false }
    } else if primary !== destination {
      return false
    }
    if destination !== source {
      source.cancelRequests()
      source.dismissDownload()
      source.resetSelection()
      source.reveal = false
      if source === isolated { leave() }
      if destination !== primary { isolated = enteredSpace(destination) }
    }
    return true
  }

  private func leave() {
    isolated?.cancelRequests()
    isolated?.dismissDownload()
    isolated?.sheet = nil
    isolated?.reveal = false
    isolated?.closePreview()
    isolated?.offered = nil
    isolated = nil
  }

  func trim() {
    for window in parked.values {
      window.trim(window === current ? 2 : 0, parked: window !== current)
    }
  }

  func dispose() {
    close()
    leave()
    for window in parked.values { window.dispose() }
    parked = [:]
    entered.removeAll()
  }

  func submit(_ request: PasswordRequest) async {
    guard prompt === request, let password = request.take() else { return }
    do {
      let attempt = try root.beginProtected()
      request.ticket = attempt
      let scope = request.entry?.id
      let remember = scope == nil && request.rememberSites
      let title = request.title
      let parent = root
      let session = try await Task.detached(priority: .userInitiated) {
        if let scope {
          return try parent.openProtected(ticket: attempt, space: scope, password: password)
        }
        let created = try parent.createNamedProtected(
          ticket: attempt, title: title, password: password)
        // Creation already succeeded. Read back the choice in Browsing
        // before reporting a storage failure, without asking for a second Space.
        if remember { _ = try? created.changeMobileSites(expected: nil, remember: true) }
        return created
      }.value
      guard prompt === request, request.ticket == attempt, !Task.isCancelled,
        session.protectedActive()
      else {
        try? session.lock()
        return
      }
      let snapshots = request.snapshots
      let link = request.link
      request.clear()
      prompt = nil
      guard let id = session.partitionId() else {
        try? session.lock()
        return
      }
      let window = park(session, id: id)
      child = enteredSpace(window)
      if remember && window.dataStore == nil {
        window.message = "Space created. Couldn’t save site data. Check Settings."
      }
      if !snapshots.isEmpty { window.reviewZen(snapshots) }
      if let link, let entry = request.entry {
        window.offered = IncomingLink(link, in: window, protectedLabel: entry.label)
        window.sheet = .keep
      }
    } catch {
      guard prompt === request else { return }
      request.ticket = nil
      request.rememberSites = false
      request.error = (error as? LabError)?.userMessage ?? "Couldn’t open this Space."
    }
  }

  private(set) var passwordRevision: UInt64?
  private(set) var savingPasswordTips = false

  func setPasswordTips(_ on: Bool) async throws {
    guard !savingPasswordTips else { return }
    savingPasswordTips = true
    defer { savingPasswordTips = false }
    let passwords = MobilePasswords(session: root)
    try await Task.detached(priority: .userInitiated) {
      try passwords.setOffersEnabled(on: on)
    }.value
    refreshPasswordTips()
  }

  private func refreshPasswordTips() {
    guard let window = current, window.sheet == .settings || window.sheet == .protections else {
      return
    }
    let revision = MobilePasswords(session: window.session).revision(space: window.side.spaceId)
    if revision != passwordRevision { passwordRevision = revision }
  }

  func poll() {
    refreshPasswordTips()
    current?.refresh()
    for window in Array(parked.values) where window.protectedSpace {
      let displaying =
        window === child
        && window.panes.contains { id in
          guard let page = window.pages[id] else { return false }
          return page.driver != nil && page.failure == nil
        }
      if !window.session.protectedDisplay(showingPage: displaying) {
        lock(window)
      }
    }
  }

  func cancel() {
    request = nil
    if let ticket = prompt?.ticket { try? root.cancelProtected(ticket: ticket) }
    prompt?.clear()
    prompt = nil
  }

  // Scene deactivation revokes all password grants. The ordinary and
  // passwordless pages keep their independent local state.
  func close() {
    cancel()
    for window in Array(parked.values) where window.protectedSpace {
      lock(window)
    }
  }
}

extension PasswordPolicy {
  var allowsTips: Bool { state == .eligible }
}

extension Browsing {
  var passwordPolicy: PasswordPolicy {
    // Observe remote policy edits even if the visible tab hasn't changed.
    _ = linkAccess?.passwordRevision
    return MobilePasswords(session: session).policy(space: side.spaceId)
  }

  // This only decides whether to explain system AutoFill in page protections.
  // WKWebView and the system own all suggestions and approval.
  func showsPasswordTip(on page: BrowserPage) -> Bool {
    guard linkAccess?.current === self, !side.locked, !separate, preview == nil,
      active === page, page.space == side.spaceId, panes.count == 1,
      !page.preview, !page.local, !page.previous, page.stopped == nil,
      page.activeOrigin?.hasPrefix("https://") == true
    else { return false }
    return passwordPolicy.allowsTips
  }

  var activeSpace: String { session.partitionId() ?? side.spaceId }
  var visibleSpaces: [SpaceChoice] {
    linkAccess?.spaces ?? []
  }

  func chooseVisible(_ id: String) {
    linkAccess?.choose(id, from: self)
  }

  // Follow the visible strip and wrap at either end. Read it again after
  // full screen closes, because a Space can lock or move while we wait.
  func stepSpace(back: Bool = false) {
    guard linkAccess?.current === self, visibleSpaces.count > 1 else { return }
    shortcut { browser in
      let spaces = browser.visibleSpaces
      guard spaces.count > 1,
        let index = spaces.firstIndex(where: { $0.id == browser.activeSpace })
      else { return }
      let next = (index + (back ? spaces.count - 1 : 1)) % spaces.count
      browser.chooseVisible(spaces[next].id)
    }
  }
}
