import Foundation
import Observation

/// Keep only a display name and a web origin. The engine owns the request
/// while the user decides, and never receives the Files destination.
@MainActor @Observable
final class FileDownload: Identifiable {
  enum Phase { case review, receiving, ready, closed }
  let id = UUID()
  let owner: UUID
  let info: DownloadDetails
  let expected: Int64?
  private(set) var phase: Phase = .review
  private(set) var received: Int64 = 0
  private(set) var url: URL?
  @ObservationIgnored private var start: (@MainActor (URL?) -> Void)?
  @ObservationIgnored private var stop: (@MainActor () -> Void)?
  private static let staging = FileManager.default.temporaryDirectory.appendingPathComponent(
    "Mellow-Downloads", isDirectory: true)
  // Only once per process, so the first new transfer clears the remains of
  // an interrupted export without disturbing other live browser windows.
  private static let cleaned: Void = {
    try? FileManager.default.removeItem(at: staging)
  }()

  static func cleanup() { _ = cleaned }

  init?(
    owner: UUID, url: String, suggested: String, status: Int, expected: Int64?,
    start: @escaping @MainActor (URL?) -> Void, stop: @escaping @MainActor () -> Void
  ) {
    guard status == 200, let details = downloadDetails(url: url, suggestion: suggested),
      expected.map({ $0 >= 0 && $0 <= Int64(details.maxBytes) }) ?? true
    else { return nil }
    self.owner = owner
    info = details
    self.expected = expected
    self.start = start
    self.stop = stop
  }

  /// The destination must not exist before WebKit opens it.
  func confirm() throws {
    guard phase == .review, let start else { return }
    Self.cleanup()
    let folder = Self.staging.appendingPathComponent(id.uuidString, isDirectory: true)
    var attributes: [FileAttributeKey: Any] = [.posixPermissions: 0o700]
    #if os(iOS)
      attributes[.protectionKey] = FileProtectionType.complete
    #endif
    try FileManager.default.createDirectory(
      at: folder, withIntermediateDirectories: true, attributes: attributes)
    let path = folder.appendingPathComponent(info.name, isDirectory: false)
    url = path
    self.start = nil
    phase = .receiving
    start(path)
  }

  func progress(_ bytes: Int64) -> Bool {
    guard phase == .receiving, bytes <= Int64(info.maxBytes),
      expected.map({ bytes <= $0 }) ?? true
    else { return false }
    received = max(bytes, received)
    return true
  }

  /// Verify the actual file even when the response had no Content-Length.
  func finish() throws {
    guard phase == .receiving, let url else { throw CocoaError(.fileReadNoSuchFile) }
    stop = nil
    let attrs = try FileManager.default.attributesOfItem(atPath: url.path)
    guard attrs[.type] as? FileAttributeType == .typeRegular,
      (attrs[.referenceCount] as? NSNumber)?.intValue == 1,
      let actual = (attrs[.size] as? NSNumber)?.int64Value, actual >= 0,
      actual <= Int64(info.maxBytes), expected.map({ actual == $0 }) ?? true
    else { throw CocoaError(.fileReadCorruptFile) }
    received = actual
    phase = .ready
  }

  func close() {
    let previous = phase
    guard previous != .closed else { return }
    phase = .closed
    if let start {
      self.start = nil
      start(nil)
    } else if previous == .receiving {
      stop?()
    }
    stop = nil
    if let url { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
    url = nil
  }
}

extension Browsing {
  func acceptsFile(from page: BrowserPage) -> Bool {
    !protectedSpace && !side.locked && fullScreenPage == nil
      && !page.closed && !page.local && !page.preview
      && capture.prompt == nil && question == nil && upload == nil && preview == nil && sheet == nil
      && !reveal
      && download == nil
      && pages[page.tab] === page
      && panes.contains(page.tab) && access?.isolated == nil && access?.child == nil
      && access?.prompt == nil
  }

  /// A verified file no longer needs its page. Files may still be reading it
  /// when a peer closes the tab or changes its address.
  func downloadNeeds(_ page: BrowserPage) -> Bool {
    guard let download, download.owner == page.key else { return false }
    return download.phase != .ready
  }

  func dismissDownload(_ file: FileDownload? = nil, message note: String? = nil) {
    guard let current = download, file == nil || file === current else { return }
    download = nil
    current.close()
    if let note { message = note }
  }

  func confirmDownload(_ file: FileDownload) {
    guard file === download, file.phase == .review else { return }
    guard !side.locked, preview == nil,
      pages.values.contains(where: {
        $0.key == file.owner && !$0.local && !$0.closed && panes.contains($0.tab)
      })
    else {
      dismissDownload(file)
      return
    }
    do { try file.confirm() } catch {
      dismissDownload(file, message: "Couldn’t prepare the download. Check the available space.")
    }
  }
}
