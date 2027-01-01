import Foundation

// UniFFI's Swift localizedDescription is a debug representation. Render
// only the static message from the session, never native error paths.
extension LabError {
  var userMessage: String {
    switch self {
    case .Profile(let message), .Select(let message), .Tab(let message), .Pair(let message),
      .TileSplit(let message), .ExistingSplit(let message),
      .Folder(let message), .Edge(let message), .Name(let message), .NameTooLong(let message),
      .Locked(let message), .Save(let message), .Address(let message), .Changed(let message),
      .NameChanged(let message), .Space(let message), .NotEmpty(let message), .LongSpace(let message),
      .Destination(let message), .NoClosed(let message), .ZenFormat(let message),
      .ZenFiles(let message),
      .PasswordLength(let message), .SpaceBusy(let message), .SpacePassword(let message),
      .LocalProfile(let message), .LocalChanged(let message), .LocalSave(let message),
      .ZenSize(let message), .ZenLimit(let message), .ZenChanged(let message),
      .ZenSave(let message), .ZenRecovery(let message), .LinkInvalid(let message),
      .LinkBusy(let message), .LinkClosed(let message), .LinkOffline(let message),
      .LinkMismatch(let message), .LinkChanged(let message), .DeviceAccess(let message),
      .ServerCode(let message), .ServerHistory(let message),
      .DeviceChanged(let message), .DeviceMissing(let message), .DeviceInvalid(let message),
      .DeviceFull(let message), .RecoveryExists(let message), .RecoveryClosed(let message),
      .NeedsUpdate(let message),
      .Filters(let message),
      .FilterScope(let message),
      .RulesTooLong(let message),
      .FiltersTooLarge(let message),
      .TooManySites(let message),
      .TooManyLists(let message),
      .ListExists(let message),
      .ListAddress(let message),
      .FilterList(let message),
      .ListPreview(let message):
      return message
    }
  }
}

extension ZenReport {
  var ordinaryPins: Set<ZenPin> {
    Set(pins.lazy.filter { !$0.essential })
  }

  func currentAddresses(_ choices: Set<ZenPin>) -> Set<String> {
    Set(pins.lazy.filter { choices.contains($0) }.map(\.tab))
  }
}

enum ZenTransfer: Sendable {
  case loading(UUID)
  case review(ZenReport)
  case previous(Sidebar)
  case problem(String)

  private static func bounded(_ selected: URL, limit: Int) throws -> Data {
    // The same reference is read again for a second file or a protected
    // Space. Its size must not come from the earlier read.
    var url = selected
    url.removeAllCachedResourceValues()
    let info = try url.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey])
    guard info.isRegularFile == true else { throw CocoaError(.fileReadCorruptFile) }
    if let size = info.fileSize, size > limit { throw CocoaError(.fileReadTooLarge) }
    let file = try FileHandle(forReadingFrom: url)
    defer { try? file.close() }
    var data = Data()
    while data.count <= limit,
      let chunk = try file.read(upToCount: min(65536, limit + 1 - data.count)), !chunk.isEmpty
    {
      data.append(chunk)
    }
    if data.count > limit {
      data.resetBytes(in: data.startIndex..<data.endIndex)
      throw CocoaError(.fileReadTooLarge)
    }
    return data
  }

  // Files can return a document that another app or a file provider still
  // owns. Read each one under its own scope and a coordinated claim, and
  // release both before the next file.
  private static func source(_ url: URL, limit: Int) throws -> Data {
    guard url.isFileURL else { throw CocoaError(.fileReadUnsupportedScheme) }
    #if canImport(Darwin)
      let scoped = url.startAccessingSecurityScopedResource()
      defer { if scoped { url.stopAccessingSecurityScopedResource() } }
      var failure: NSError?
      var result: Result<Data, Error>?
      NSFileCoordinator(filePresenter: nil).coordinate(
        readingItemAt: url, options: [], error: &failure
      ) { current in
        result = Result { try bounded(current, limit: limit) }
      }
      if let failure { throw failure }
      guard let result else { throw CocoaError(.fileReadUnknown) }
      return try result.get()
    #else
      return try bounded(url, limit: limit)
    #endif
  }

  /// One sidebar snapshot, or that snapshot and a session file in either
  /// order. Every call reads the files again. Only the URLs outlive it.
  static func read(_ files: [URL], replacing: String? = nil, session: Session) -> ZenTransfer {
    let pair = files.count == 2
    do {
      guard let first = files.first, files.count <= 2 else { return .problem(tooMany) }
      let limit = Int(zenFileLimit())
      var data = try source(first, limit: limit)
      defer { data.resetBytes(in: data.startIndex..<data.endIndex) }
      guard pair else { return .review(try session.reviewZen(bytes: data)) }
      var extra = try source(files[1], limit: limit)
      defer { extra.resetBytes(in: extra.startIndex..<extra.endIndex) }
      return .review(try session.reviewZenPair(first: data, second: extra, replacing: replacing))
    } catch let error as LabError { return .problem(error.userMessage) } catch CocoaError
      .fileReadTooLarge
    {
      return .problem(
        pair ? "Choose files up to 32 MB each." : "Choose a Zen snapshot up to 32 MB.")
    } catch {
      return .problem(
        pair
          ? "Couldn’t read one of these files. Choose the Zen snapshot and its session file again."
          : "Couldn’t read this file. Choose a Zen session snapshot.")
    }
  }

  static let tooMany = "Choose the Zen snapshot alone or with one session file."
}

extension Browsing {
  func cancelTransfer() {
    zenFiles = []
    zenAdding = nil
    zenProblem = nil
    if case .review(let report) = transfer { session.cancelZen(ticket: report.ticket) }
    transfer = nil
  }

  func reviewZen(_ files: [URL]) {
    guard !side.locked, preview == nil, !files.isEmpty, files.allSatisfy(\.isFileURL) else {
      return
    }
    cancelTransfer()
    sheet = .importZen
    guard files.count <= 2 else {
      transfer = .problem(ZenTransfer.tooMany)
      return
    }
    loadZen(files) { ZenTransfer.read(files, session: $0) }
  }

  private func loadZen(
    _ files: [URL]?, work: @escaping @Sendable (Session) -> ZenTransfer
  ) {
    let id = UUID()
    zenProblem = nil
    transfer = .loading(id)
    write(work) { [weak self, session] result in
      guard let self, case .loading(id) = self.transfer, self.sheet == .importZen, !self.side.locked
      else {
        if case .review(let report) = result { session.cancelZen(ticket: report.ticket) }
        return
      }
      // A protected Space receives its files from the ordinary review and
      // never asks for more, so it keeps no reference to them.
      if case .review = result {
        if let files, !protectedSpace { zenFiles = files }
      } else {
        zenFiles = []
      }
      transfer = result
    }
  }

  /// The first review and its pin choices stay on screen while the second
  /// file is read. A cancelled picker, a wrong file or a failed read leaves
  /// them as they were.
  func addZenTabs(_ picked: Result<URL, Error>, for ticket: String) {
    guard sheet == .importZen, !side.locked, preview == nil, !protectedSpace, zenAdding == nil,
      zenFiles.count == 1, case .review(let shown) = transfer, shown.ticket == ticket
    else { return }
    guard case .success(let file) = picked, file.isFileURL else {
      zenProblem = "Couldn’t open the selected session file."
      return
    }
    let files = zenFiles + [file]
    // The session keeps a review only while it has something to import or
    // choose. Nothing else can be replaced in place.
    let replacing = shown.canImport || !shown.sources.isEmpty ? shown.ticket : nil
    let id = UUID()
    zenAdding = id
    zenProblem = nil
    write({ ZenTransfer.read(files, replacing: replacing, session: $0) }) {
      [weak self, session] result in
      guard let self, zenAdding == id, sheet == .importZen, !side.locked,
        case .review(let current) = transfer, current.ticket == shown.ticket
      else {
        if case .review(let report) = result { session.cancelZen(ticket: report.ticket) }
        return
      }
      zenAdding = nil
      switch result {
      case .review:
        zenFiles = files
        transfer = result
      case .problem(let message): zenProblem = message
      case .loading, .previous: break
      }
    }
  }

  func selectZenSource(_ index: Int) {
    guard sheet == .importZen, !side.locked, zenAdding == nil, case .review(let review) = transfer,
      review.sources.indices.contains(index), let choice = UInt32(exactly: index)
    else { return }
    let ticket = review.ticket
    loadZen(nil) { session in
      defer { session.cancelZen(ticket: ticket) }
      do { return .review(try session.selectZenSource(ticket: ticket, index: choice)) } catch let
        error as LabError
      { return .problem(error.userMessage) } catch {
        return .problem("Couldn’t open this review. Select the files again.")
      }
    }
  }

  func protectZen(_ entry: ProtectedEntry? = nil) {
    guard sheet == .importZen, !side.locked, zenAdding == nil, let access, !zenFiles.isEmpty,
      case .review(let report) = transfer, report.protectedNote != nil
    else { return }
    let files = zenFiles
    sheet = nil
    reveal = false
    access.start(entry, snapshots: files)
  }

  func importZen(_ current: Set<String>) {
    guard sheet == .importZen, zenAdding == nil, case .review(let review) = transfer,
      review.canImport
    else { return }
    let ticket = review.ticket
    transfer = nil
    sheet = nil
    write({ try $0.confirmZen(ticket: ticket, useCurrent: Array(current)) }) { [weak self] space in
      guard let self else { return }
      choose(space)
      reveal = !docked
    }
  }

  func showBeforeImport(_ space: String = "") {
    guard !side.locked, preview == nil else { return }
    sheet = .beforeImport
    let id = UUID()
    transfer = .loading(id)
    write({ core -> ZenTransfer in
      do {
        if let saved = try core.beforeImport(space: space) { return .previous(saved) }
        return .problem("There’s no recovery copy on this device yet.")
      } catch {
        return .problem("Couldn’t read the recovery copy.")
      }
    }) { [weak self] result in
      guard let self, case .loading(id) = self.transfer, self.sheet == .beforeImport else { return }
      transfer = result
    }
  }

  func deleteBeforeImport() {
    guard sheet == .beforeImport, case .previous = transfer else { return }
    sheet = nil
    write { try $0.forgetBeforeImport() }
  }
}
