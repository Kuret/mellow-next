import Foundation
import Observation

@MainActor @Observable
final class PasswordRequest {
  let entry: ProtectedEntry?
  var password = ""
  var first: String?
  var error: String?
  var ticket: String?

  private(set) var snapshot: URL?

  init(entry: ProtectedEntry?, snapshot: URL? = nil) {
    self.entry = entry
    self.snapshot = snapshot
  }

  func clear() {
    snapshot = nil
    password = ""
    first = nil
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
      error = "The passwords don’t match. Enter a new password."
    } else if value.unicodeScalars.count < 15
      || value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    {
      error = "Choose a password of 15 to 256 characters."
    } else {
      first = value
    }
    return nil
  }
}

/// One local grant. Every request has a separate identity so a password job
/// finishing after cancellation can neither populate nor reopen a later view.
@MainActor @Observable
final class SpaceAccess {
  private let root: Session
  private(set) var prompt: PasswordRequest?
  private(set) var child: Browsing?
  private(set) var isolated: Browsing?
  @ObservationIgnored private var parked = [String: Browsing]()
  var hasParkedEdits: Bool { parked.values.contains { $0.hasLocalEdits } }

  func drainParked() async {
    for profile in Array(parked.values) { await profile.drain() }
  }
  @ObservationIgnored private var request: UUID?

  init(root: Session) {
    self.root = root
  }

  func start(_ entry: ProtectedEntry? = nil, snapshot: URL? = nil) {
    guard prompt == nil, child == nil, isolated == nil, !root.sidebar().locked else { return }
    request = nil
    prompt = PasswordRequest(entry: entry, snapshot: snapshot)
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
    if let id, let known = parked[id] {
      known.refresh()
      if !known.side.locked { isolated = known }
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
      let window = Browsing(session: session)
      window.lockWindow = { [weak self] in self?.leave() }
      parked[id] = window
      isolated = window
    }
  }

  private func leave() {
    isolated?.cancelRequests()
    isolated?.dismissDownload()
    isolated?.sheet = nil
    isolated?.reveal = false
    isolated?.dismissPreview()
    isolated?.offered = nil
    isolated = nil
  }

  func trim() {
    for window in parked.values {
      window.trim(window === isolated ? 2 : 0, parked: window !== isolated)
    }
  }

  func dispose() {
    close()
    leave()
    for window in parked.values { window.dispose() }
    parked = [:]
  }

  func submit(_ request: PasswordRequest) async {
    guard prompt === request, let password = request.take() else { return }
    do {
      let attempt = try root.beginProtected()
      request.ticket = attempt
      let scope = request.entry?.id
      let parent = root
      let session = try await Task.detached(priority: .userInitiated) {
        if let scope {
          return try parent.openProtected(ticket: attempt, space: scope, password: password)
        }
        return try parent.createProtected(ticket: attempt, password: password)
      }.value
      guard prompt === request, request.ticket == attempt, !Task.isCancelled,
        session.protectedActive()
      else {
        try? session.lock()
        return
      }
      let snapshot = request.snapshot
      request.clear()
      prompt = nil
      let window = Browsing(session: session)
      window.lockWindow = { [weak self] in self?.close() }
      child = window
      if let snapshot { window.reviewZen(snapshot) }
    } catch {
      guard prompt === request else { return }
      request.ticket = nil
      request.error = (error as? LabError)?.userMessage ?? "Couldn’t open this Space."
    }
  }

  func poll() {
    isolated?.refresh()
    guard let child else { return }
    guard child.session.protectedActive() else {
      close()
      return
    }
    child.refresh()
  }

  func close() {
    request = nil
    guard child != nil || prompt != nil else { return }
    prompt?.clear()
    prompt = nil
    let window = child
    child = nil
    try? root.lockProtectedSpaces()
    window?.dispose()
  }
}
