import Foundation
import Observation

/// Keep the pending invitation in the session. A dismissed sheet can resume it
/// after a restart without saving a QR image or code to SwiftUI scene storage.
@MainActor @Observable
final class DeviceSetup {
  enum Result {
    case update
    case dismissed
    case connected(Session?)
  }

  private let session: Session
  private(set) var page: DeviceLink?
  private(set) var busy = false
  private(set) var failure: String?

  init(session: Session) {
    self.session = session
    self.page = try? session.deviceLink()
  }

  var canScan: Bool { page?.step == .enter || page?.step == .serverEntry }
  var acceptsCode: Bool { canScan || page?.step == .approve }
  var canCancel: Bool {
    guard let page else { return false }
    return !page.id.isEmpty && page.step != .install && page.step != .backupCode
  }

  static func recognizes(_ text: String, serverChange: Bool = false) -> Bool {
    guard text.utf8.count <= 768, text.utf8.allSatisfy({ (33...126).contains($0) }) else {
      return false
    }
    if serverChange { return text.hasPrefix("mellow-server-v1:") }
    return text.hasPrefix("mellow-link-v1:") || text.hasPrefix("mellow-setup-v1:")
      || text.hasPrefix("mellow-recovery-v1:")
  }

  func invitation() -> String? {
    guard let page, page.step == .share || page.step == .backupCode else { return nil }
    return try? session.deviceLinkText(id: page.id)
  }

  func image() -> Data? {
    guard let page, page.step == .share || page.step == .backupCode else { return nil }
    return try? session.deviceLinkQr(id: page.id)
  }

  func verification() -> String? {
    guard let page, page.step == .verify,
      let digits = try? session.deviceLinkText(id: page.id), digits.utf8.count == 8
    else { return nil }
    return String(digits.prefix(4)) + " " + String(digits.suffix(4))
  }

  var waiting: DeviceLink? {
    guard !busy, failure == nil, let page,
      page.step == .share || page.step == .verify || page.step == .sent
    else { return nil }
    return page
  }

  /// A dismissed or superseded sheet can only finish its read, never install a link.
  func waitForPeer(_ expected: DeviceLink) async -> Bool {
    let session = self.session
    var seconds = 3
    for _ in 0..<120 {
      guard waiting == expected else { return false }
      do {
        try await Task.sleep(for: .seconds(seconds))
        guard !Task.isCancelled, waiting == expected else { return false }
        let ready = try await Task.detached {
          try session.linkReady(id: expected.id, step: expected.step)
        }.value
        if ready { return !Task.isCancelled && waiting == expected }
        seconds = 5
      } catch LabError.LinkOffline, LabError.LinkBusy {
        seconds = min(seconds * 2, 30)
      } catch {
        return false
      }
    }
    return false
  }

  // QR recognition and pasting reach only the review step. Connecting to a
  // new server always takes a separate tap after its address is displayed.
  func submit(
    _ value: String = "", cancel: Bool = false, backup: Bool = false, changeServer: Bool = false
  ) async -> Result {
    guard !busy, let current = page, current.step != .unavailable, !cancel || canCancel else {
      return .update
    }
    let command: LinkCommand
    if cancel {
      command = .cancel
    } else if changeServer {
      guard current.canChangeServer else { return .update }
      command = .changeServer
    } else {
      switch current.step {
      case .enter, .serverEntry: command = .review
      case .serverReview: command = .confirmServer
      case .linked: command = backup ? .backup : .invite
      case .approve: command = .approve
      default: command = .next
      }
    }
    let session = self.session
    let body = acceptsCode && !cancel ? value.trimmingCharacters(in: .whitespacesAndNewlines) : ""
    busy = true
    failure = nil
    defer { busy = false }
    do {
      let next = try await Task.detached(priority: .userInitiated) {
        try session.changeLink(id: current.id, command: command, value: body)
      }.value
      if let next {
        page = nil
        return .connected(next)
      }
      page = try session.deviceLink()
      if cancel || current.step == .backupCode || page?.step == .unavailable { return .dismissed }
      if page?.step == .linked { return .connected(nil) }
    } catch {
      page = try? session.deviceLink()
      failure = (error as? LabError)?.userMessage ?? "Couldn’t update the device link. Try again."
    }
    return .update
  }

  /// Runs one step for the Sync sheet and returns a problem to show there.
  func advance(
    _ code: String, in browser: Browsing, cancel: Bool = false, changeServer: Bool = false,
    active: @MainActor () -> Bool, connected: @MainActor (Session) -> Void
  ) async -> String? {
    let changing = page?.step == .serverReview
    var problem: String?
    await browser.holdLinks {
      if !cancel, !browser.side.paired, !(await browser.readyToSwitch()) {
        problem = "Finish downloads, save your edits and close recovery copies before connecting."
        return
      }
      guard active(), browser.sheet == .sync else { return }
      switch await submit(code, cancel: cancel, changeServer: changeServer) {
      case .update: break
      case .dismissed:
        if browser.sheet == .sync { browser.sheet = nil }
      case .connected(let next):
        browser.sheet = nil
        if let next {
          connected(next)
        } else {
          browser.message = changing ? "Server key updated." : "Device connected."
        }
      }
    }
    return problem
  }
}
@MainActor @Observable
final class LinkedDevices {
  private let session: Session
  private(set) var peers: [SyncDevice] = []
  private(set) var notice: String?
  private(set) var errorText: String?
  private(set) var busy = false

  init(session: Session) {
    self.session = session
  }

  func load(removing: SyncDevice? = nil) async {
    guard !busy else { return }
    if let removing {
      guard !removing.current,
        peers.contains(where: { $0.id == removing.id && $0.revision == removing.revision })
      else { return }
    }
    busy = true
    defer { busy = false }
    notice = nil
    errorText = nil
    let session = self.session
    do {
      if let removing {
        try await Task.detached(priority: .userInitiated) {
          try session.removeLinkedDevice(device: removing)
        }.value
        notice =
          removing.recovery
          ? "Recovery code removed." : "Device removed. Remaining devices will use new sync keys."
      }
      peers = try await Task.detached(priority: .userInitiated) { try session.linkedDevices() }
        .value
    } catch {
      peers = []
      errorText = (error as? LabError)?.userMessage ?? "Couldn’t load linked devices. Try again."
    }
  }
}
