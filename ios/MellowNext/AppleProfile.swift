import Foundation
import Observation

/// Owns the ordinary window and replaces it when another profile opens.
@MainActor @Observable
final class AppleProfile {
  var browser: Browsing?
  var busy = false
  var error: String?
  var tests = false
  var foreground = false
  var resigning = false
  @ObservationIgnored private let opener: @Sendable (URL?, Session?) throws -> Session
  @ObservationIgnored private let folders: PageFilters.Folders?
  @ObservationIgnored private var connection: (metered: Bool, online: Bool)?
  // The newest address that no window has opened. It is never read back
  // from a Preview, so nothing from a previous profile can end up here.
  @ObservationIgnored private var incoming: String?
  @ObservationIgnored private var waitingForDownload = false

  init(
    folders: PageFilters.Folders? = nil,
    opener: @escaping @Sendable (URL?, Session?) throws -> Session
  ) {
    self.folders = folders
    self.opener = opener
  }

  /// List downloads follow this. A new window starts with the latest state.
  func network(metered: Bool, online: Bool) {
    connection = (metered, online)
    browser?.filters.network(metered: metered, online: online)
  }

  func load(_ source: URL? = nil) {
    guard !busy, source != nil || browser == nil else { return }
    busy = true
    if browser == nil {
      FileDownload.cleanup()
      UploadCopies.cleanup()
    }
    browser?.sheet = nil
    let current = browser?.session
    let opener = self.opener
    Task {
      defer { busy = false }
      do {
        if let browser, !(await browser.readyToSwitch()) {
          error = "Finish downloads, save your edits and close recovery copies before connecting."
          return
        }
        let session = try await Task.detached(priority: .userInitiated) {
          try opener(source, current)
        }.value
        install(session)
      } catch {
        self.error =
          source == nil
          ? "Couldn’t open this browser profile." : "Couldn’t import the selected device profile."
      }
    }
  }

  func showsSidebar(_ window: Browsing) -> Bool {
    foreground && !resigning && browser === window && !busy && error == nil && !tests
  }

  func install(_ session: Session) {
    guard browser?.hasLocalEdits != true else {
      error = "Save your edits and restart to finish switching profiles."
      return
    }
    browser?.dispose()
    let next = Browsing(session: session, folders: folders)
    if let connection {
      next.filters.network(metered: connection.metered, online: connection.online)
    }
    next.host = self
    browser = next
  }

  func preview(_ url: URL) {
    guard let link = webAddress(url: url.absoluteString) else { return }
    incoming = link.url
    waitingForDownload = false
  }

  /// A Preview would close the Sync sheet and then stop the switch or end
  /// with the old window. The active scene calls this again until a window
  /// can take the address. Leaving the app would close an unseen Preview.
  func openIncoming() {
    guard let url = incoming, !busy, let browser, !browser.changingProfile, browser.sheet != .sync
    else { return }
    let window = browser.access?.isolated ?? browser
    guard !window.side.locked, !window.changingProfile, window.sheet != .sync else { return }
    // Keep the staged file until Files has finished with it. Close password
    // grants once on arrival, not on every frame while the link waits.
    guard window.download?.phase != .ready else {
      if !waitingForDownload {
        waitingForDownload = true
        browser.access?.close()
      }
      return
    }
    incoming = nil
    window.incoming(url)
  }
}
