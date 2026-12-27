import Foundation
import Observation

@MainActor @Observable
final class PasswordRequest {
  let entry: ProtectedEntry?
  var password = ""
  var first: String?
  var error: String?
  var ticket: String?

  init(entry: ProtectedEntry?) {
    self.entry = entry
  }

  func clear() {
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
      error = "Choose a password with at least 15 characters."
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

  init(root: Session) {
    self.root = root
  }

  func start(_ entry: ProtectedEntry? = nil) {
    guard prompt == nil, child == nil, !root.sidebar().locked else { return }
    prompt = PasswordRequest(entry: entry)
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
      request.clear()
      prompt = nil
      let window = Browsing(session: session)
      window.lockWindow = { [weak self] in self?.close() }
      child = window
    } catch {
      guard prompt === request else { return }
      request.ticket = nil
      request.error = (error as? LabError)?.userMessage ?? "Couldn’t open this Space."
    }
  }

  func poll() {
    guard let child else { return }
    guard child.session.protectedActive() else {
      close()
      return
    }
    child.refresh()
  }

  func close() {
    guard child != nil || prompt != nil else { return }
    prompt?.clear()
    prompt = nil
    let window = child
    child = nil
    try? root.lockProtectedSpaces()
    window?.dispose()
  }
}
