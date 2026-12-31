#if MELLOW_SITE_CHECK
  import Foundation

  #if !os(iOS) || targetEnvironment(simulator)
    /// The browser UI test gets a new empty folder for each launch.
    enum BrowserCheck {
      static let directory: URL? = {
        guard ProcessInfo.processInfo.environment["MELLOW_BROWSER_CHECK"] == "1" else { return nil }
        let parent = FileManager.default.temporaryDirectory.appendingPathComponent(
          "MellowBrowserUITests", isDirectory: true)
        // Only this test writes here, so an earlier launch can be removed.
        try? FileManager.default.removeItem(at: parent)
        return parent.appendingPathComponent(UUID().uuidString, isDirectory: true)
      }()

      /// The plain test profile has no Keychain item. Its two tabs point to
      /// pages that this session serves on the loopback interface.
      static func open(_ directory: URL) throws -> Session {
        let session = try Session.open(directory: directory.path, profile: nil)
        let first = try session.page(isolated: false)
        let second = try session.linkedPage()
        for (page, name) in [(first, "Fixture one"), (second, "Fixture two")] {
          let tab = try session.openUrl(space: "", url: page.url)
          try session.beginRename(space: false, target: tab.id).save(title: name)
        }
        return session
      }
    }
  #endif

  enum SiteCheckPhase: Equatable {
    case start, closeApp, ready, interrupted, expired
  }

  /// Only the separate test bundle creates this directory. The receipt
  /// records test identifiers before WebKit opens a store and is consumed
  /// before any request can refresh the data it is supposed to verify.
  @MainActor
  final class SiteCheckStore {
    enum Action: String { case regular, save, verify, discard }
    enum SimulatorRun: String { case start, reopen }

    private struct Receipt: Codable {
      let process: UUID
      var stores: [UUID] = []
      var saved: SiteFixtures?
      var finished: Date?
    }
    private static let launch = UUID()
    private static var inUse = false
    private let process: UUID
    private let now: () -> Date
    private let directory: URL
    private let simulatorRun: SimulatorRun?
    private let files = FileManager.default
    private var path: URL { directory.appendingPathComponent("pending.plist") }
    private var pending: Receipt?

    init(
      parent: URL, simulatorRun: SimulatorRun? = nil, process: UUID? = nil,
      now: @escaping () -> Date = Date.init
    ) {
      self.process = process ?? Self.launch
      self.now = now
      self.simulatorRun = simulatorRun
      let folder = simulatorRun == nil ? "MellowSiteTests" : "MellowSimulatorTests"
      self.directory = parent.appendingPathComponent(folder, isDirectory: true)
    }

    private func read() throws -> Receipt? {
      guard files.fileExists(atPath: path.path) else {
        // The app may have exited between creating the folder and writing
        // the first journal entry. No store can be in use at that point.
        return files.fileExists(atPath: directory.path) ? Receipt(process: process) : nil
      }
      let receipt = try PropertyListDecoder().decode(Receipt.self, from: Data(contentsOf: path))
      guard receipt.stores.count <= 4, Set(receipt.stores).count == receipt.stores.count else {
        throw SiteCheckError.store
      }
      return receipt
    }

    private func write(_ value: Receipt) throws {
      try PropertyListEncoder().encode(value).write(to: path, options: .atomic)
      pending = value
    }

    private func phase(of value: Receipt?) -> SiteCheckPhase {
      guard let value else { return .start }
      guard let saved = value.saved, let finished = value.finished,
        saved.valid, saved.stores == value.stores
      else { return .interrupted }
      let age = now().timeIntervalSince(finished)
      guard age >= 0, age < 1800 else { return .expired }
      return value.process == process ? .closeApp : .ready
    }

    func phase() throws -> SiteCheckPhase {
      guard !Self.inUse else { throw SiteCheckError.busy }
      return try phase(of: read())
    }

    /// Reclaim an interrupted UI test on the next run. Its receipt must stay
    /// separate from any restart check the user left in progress.
    func prepare(erase: @escaping (UUID) async throws -> Void) async throws -> SiteCheckPhase {
      let current = try phase()
      switch simulatorRun {
      case .start where current != .start:
        try await run(.discard, erase: erase) { _ in throw SiteCheckError.cleanup }
        return try phase()
      case .reopen where current != .ready:
        throw SiteCheckError.restart
      default:
        return current
      }
    }

    private func begin() throws {
      guard !files.fileExists(atPath: directory.path) else { throw SiteCheckError.cleanup }
      try files.createDirectory(at: directory, withIntermediateDirectories: true)
      #if os(iOS)
        try files.setAttributes(
          [.protectionKey: FileProtectionType.complete], ofItemAtPath: directory.path)
        var folder = directory
        var flags = URLResourceValues()
        flags.isExcludedFromBackup = true
        try folder.setResourceValues(flags)
      #endif
      try write(Receipt(process: process))
    }

    private func record(_ id: UUID) throws {
      guard var receipt = pending, !receipt.stores.contains(id), receipt.stores.count < 4
      else { throw SiteCheckError.store }
      receipt.stores.append(id)
      try write(receipt)
    }

    private func remove(_ id: UUID, using erase: (UUID) async throws -> Void) async throws {
      guard var receipt = pending, let i = receipt.stores.firstIndex(of: id)
      else { throw SiteCheckError.store }
      try await erase(id)
      receipt.stores.remove(at: i)
      try write(receipt)
    }

    private func clean(_ erase: (UUID) async throws -> Void) async throws {
      for id in pending?.stores ?? [] {
        do { try await remove(id, using: erase) } catch { continue }
      }
      guard pending?.stores.isEmpty == true else { throw SiteCheckError.cleanup }
      try files.removeItem(at: directory)
      pending = nil
    }

    func run(
      _ action: Action, erase: @escaping (UUID) async throws -> Void,
      load: @escaping (SiteVisit) async throws -> Void
    ) async throws {
      guard !Self.inUse else { throw SiteCheckError.busy }
      Self.inUse = true
      defer { Self.inUse = false }
      pending = try read()
      let saved: SiteFixtures?
      switch action {
      case .regular, .save:
        guard pending == nil else { throw SiteCheckError.store }
        try begin()
        saved = nil
      case .verify:
        guard phase(of: pending) == .ready, let fixture = pending?.saved else {
          throw SiteCheckError.restart
        }
        saved = fixture
        try write(Receipt(process: process, stores: fixture.stores))
      case .discard:
        guard pending != nil else { return }
        try write(Receipt(process: process, stores: pending?.stores ?? []))
        try await clean(erase)
        return
      }
      let result: Result<Void, Error>
      do {
        if action == .regular {
          try await SiteDataCheck.run(
            record: self.record, erase: { try await self.remove($0, using: erase) }, load: load)
        } else {
          let fixtures = try await SiteDataCheck.restart(
            directory: directory.appendingPathComponent("Session"), saved: saved,
            record: { id in
              if let saved {
                guard saved.stores.contains(id) else { throw SiteCheckError.store }
              } else {
                try self.record(id)
              }
            }, load: load)
          try Task.checkCancellation()
          if action == .save {
            guard var receipt = pending, receipt.stores == fixtures.stores else {
              throw SiteCheckError.store
            }
            receipt.saved = fixtures
            receipt.finished = now()
            try write(receipt)
            return
          }
        }
        result = .success(())
      } catch {
        result = .failure(error)
      }
      try await clean(erase)
      try result.get()
    }
  }
#endif
