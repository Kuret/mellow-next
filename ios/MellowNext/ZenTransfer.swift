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
      .Space(let message), .NotEmpty(let message), .LongSpace(let message),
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
      .DeviceFull(let message), .RecoveryExists(let message), .RecoveryClosed(let message):
      return message
    }
  }
}

enum ZenTransfer: Sendable {
  case loading(UUID)
  case review(ZenReport)
  case previous(Sidebar)
  case problem(String)

  private static func bounded(_ selected: URL, limit: Int) throws -> Data {
    // The same reference is read again in a protected Space. Its size must
    // not come from the earlier read.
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
  // owns. Read it under its own scope and a coordinated claim.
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

  static func read(_ url: URL, session: Session) -> ZenTransfer {
    do {
      var data = try source(url, limit: Int(zenFileLimit()))
      defer { data.resetBytes(in: data.startIndex..<data.endIndex) }
      return .review(try session.reviewZen(bytes: data))
    } catch let error as LabError { return .problem(error.userMessage) } catch CocoaError
      .fileReadTooLarge
    { return .problem("Choose a Zen snapshot up to 32 MB.") } catch {
      return .problem("Couldn’t read this file. Choose a Zen session snapshot.")
    }
  }
}

extension Browsing {
  func cancelTransfer() {
    zenSource = nil
    if case .review(let report) = transfer { session.cancelZen(ticket: report.ticket) }
    transfer = nil
  }

  func reviewZen(_ file: URL) {
    guard !side.locked, preview == nil, file.isFileURL else { return }
    cancelTransfer()
    sheet = .importZen
    loadZen(file) { ZenTransfer.read(file, session: $0) }
  }

  private func loadZen(
    _ source: URL?, work: @escaping @Sendable (Session) -> ZenTransfer
  ) {
    let id = UUID()
    transfer = .loading(id)
    write(work) { [weak self, session] result in
      guard let self, case .loading(id) = self.transfer, self.sheet == .importZen, !self.side.locked
      else {
        if case .review(let report) = result { session.cancelZen(ticket: report.ticket) }
        return
      }
      if !separate, case .review(let report) = result, report.protectedNote != nil {
        zenSource = source
      }
      transfer = result
    }
  }

  func selectZenSource(_ index: Int) {
    guard sheet == .importZen, !side.locked, case .review(let review) = transfer,
      review.sources.indices.contains(index), let choice = UInt32(exactly: index)
    else { return }
    let ticket = review.ticket
    loadZen(nil) { session in
      defer { session.cancelZen(ticket: ticket) }
      do { return .review(try session.selectZenSource(ticket: ticket, index: choice)) } catch let
        error as LabError
      { return .problem(error.userMessage) } catch {
        return .problem("Couldn’t open this review. Select the snapshot again.")
      }
    }
  }

  func protectZen(_ entry: ProtectedEntry? = nil) {
    guard sheet == .importZen, !side.locked, let access, let file = zenSource,
      case .review(let report) = transfer, report.protectedNote != nil
    else { return }
    sheet = nil
    reveal = false
    access.start(entry, snapshot: file)
  }

  func importZen(_ current: Set<String>) {
    guard sheet == .importZen, case .review(let review) = transfer, review.canImport else { return }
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
