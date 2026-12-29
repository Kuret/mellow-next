#if MELLOW_SITE_CHECK
  import Foundation

  /// A visit always uses a new tab. The second request reloads that tab.
  @MainActor
  struct SiteVisit {
    let number: Int
    let probe: Page
    let browser: Browsing
    let page: BrowserPage
    let origin: Session
    let restored: Bool

    func accepts(_ value: Evidence, requests: UInt32) -> Bool {
      let fresh: UInt32 = restored ? 0 : 1
      return (requests == 1 || requests == 2) && value.ready == requests
        && value.stored == requests && value.leaks == 0 && value.fresh == fresh
        && value.restored == requests - fresh && value.reusedTab == requests - 1
    }
  }

  enum SiteCheckError: Error {
    case space, store, tab, page, timeout, mismatch, cleanup
  }

  /// Keep the browser decisions identical in the Swift command-line test
  /// and the on-device run. Only WebKit can report the actual site data.
  @MainActor
  final class SiteDataCheck {
    private let ordinary: Browsing
    private let spaces: SpaceAccess
    private var stores: [UUID: UInt8] = [:]
    private var retired = Set<UUID>()
    private var count = 0
    private let load: (SiteVisit) async throws -> Void
    private let erase: (UUID) async throws -> Void

    private init(
      root: Session,
      erase: @escaping (UUID) async throws -> Void,
      load: @escaping (SiteVisit) async throws -> Void
    ) throws {
      let browser = Browsing(session: root)
      guard let access = browser.access else { throw SiteCheckError.space }
      self.ordinary = browser
      self.spaces = access
      self.load = load
      self.erase = erase
    }

    static func run(
      erase: @escaping (UUID) async throws -> Void,
      load: @escaping (SiteVisit) async throws -> Void
    ) async throws {
      let directory = FileManager.default.temporaryDirectory.appendingPathComponent(
        UUID().uuidString)
      defer { try? FileManager.default.removeItem(at: directory) }
      let root = try Session.open(directory: directory.path, profile: nil)
      let test = try SiteDataCheck(root: root, erase: erase, load: load)
      let result: Result<Void, Error>
      do {
        try await test.exercise()
        result = .success(())
      } catch {
        result = .failure(error)
      }
      test.ordinary.dispose()
      // Only remove IDs we allocated in this run. The default WebKit
      // store and every pre-existing named profile are out of scope.
      var clean = true
      for id in test.stores.keys where !test.retired.contains(id) {
        do { try await erase(id) } catch { clean = false }
      }
      try result.get()
      guard clean else { throw SiteCheckError.cleanup }
    }

    private func visit(_ slot: UInt8, restored: Bool) async throws {
      try Task.checkCancellation()
      guard let browser = spaces.current, let store = browser.dataStore,
        !retired.contains(store), restored ? stores[store] == slot : stores[store] == nil
      else { throw SiteCheckError.store }
      stores[store] = slot
      let probe = try ordinary.session.storagePage(slot: slot)
      browser.submit(probe.url)
      await browser.drain()
      guard let page = browser.active, page.url == probe.url, !page.closed else {
        throw SiteCheckError.tab
      }
      count += 1
      try await load(
        SiteVisit(
          number: count, probe: probe, browser: browser,
          page: page, origin: ordinary.session, restored: restored))
      browser.close(page.tab)
      await browser.drain()
      guard page.closed, browser.active == nil else { throw SiteCheckError.tab }
    }

    private func main() throws {
      guard let current = spaces.current else { throw SiteCheckError.space }
      spaces.main(from: current)
      guard spaces.current === ordinary else { throw SiteCheckError.space }
    }

    @discardableResult
    private func isolated(_ id: String? = nil) async throws -> String {
      try main()
      spaces.open(id, title: "Field", from: ordinary)
      await ordinary.drain()
      guard let actual = spaces.isolated?.isolatedID, id == nil || id == actual else {
        throw SiteCheckError.space
      }
      return actual
    }

    @discardableResult
    private func protected(_ id: String? = nil) async throws -> String {
      try main()
      let password = "Field notes for an offline device check"
      let entry = ordinary.session.protectedSpaces().first { $0.id == id }
      guard id == nil || entry != nil else { throw SiteCheckError.space }
      spaces.start(entry)
      guard let prompt = spaces.prompt else { throw SiteCheckError.space }
      if id == nil {
        prompt.password = password
        await spaces.submit(prompt)
        prompt.rememberSites = true
      }
      prompt.password = password
      await spaces.submit(prompt)
      guard let actual = spaces.child?.session.partitionId(), id == nil || id == actual else {
        throw SiteCheckError.space
      }
      return actual
    }

    private func lock() throws {
      guard let browser = spaces.current, browser !== ordinary else { throw SiteCheckError.space }
      spaces.lock(browser)
      guard spaces.current === ordinary else { throw SiteCheckError.space }
    }

    private func clear(_ slot: UInt8) async throws {
      guard let browser = spaces.current, let old = browser.dataStore, stores[old] == slot else {
        throw SiteCheckError.store
      }
      browser.resetSites()
      await browser.drain()
      await browser.clearRetiredSites { id in
        guard id == old else { throw SiteCheckError.store }
        try await self.erase(id)
        self.retired.insert(id)
      }
      guard retired.contains(old), try browser.session.retiredMobileSites().isEmpty else {
        throw SiteCheckError.cleanup
      }
      try await visit(slot, restored: false)
    }

    private func exercise() async throws {
      try await visit(0, restored: false)
      let second = try ordinary.session.createSpace(title: "Plans")
      ordinary.refresh()
      ordinary.choose(second)
      await ordinary.drain()
      guard ordinary.side.spaceId == second else { throw SiteCheckError.space }
      try await visit(0, restored: true)

      let a = try await isolated()
      try await visit(1, restored: false)
      try await visit(1, restored: true)
      let b = try await isolated()
      guard b != a else { throw SiteCheckError.space }
      try await visit(2, restored: false)
      try await isolated(a)
      try await visit(1, restored: true)
      try lock()
      try await isolated(a)
      try await visit(1, restored: true)
      try await clear(1)
      try await isolated(b)
      try await visit(2, restored: true)

      let secret = try await protected()
      try await visit(3, restored: false)
      try await visit(3, restored: true)
      try lock()
      try await protected(secret)
      try await visit(3, restored: true)
      try await clear(3)

      try main()
      try await visit(0, restored: true)
      try await clear(0)
      try await isolated(b)
      try await visit(2, restored: true)
    }
  }
#endif
