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
    let sessionAtOpen: Bool?

    /// Exercise the first real load in this data store, before the site data
    /// fixture is displayed. The extra tab never becomes a storage sample.
    func checkFilters(
      load: (BrowserPage, String) async throws -> FilterReport
    ) async throws -> FilterReport {
      try await withTestPage(make: origin.filterPage, load: load)
    }

    func checkForm(
      load: (BrowserPage, String, Visit) async throws -> FormStatus
    ) async throws -> FormStatus {
      try await withTestPage(make: origin.formPage) { target, id in
        guard let initial = origin.currentVisit(tab: target.tab), initial.url == target.url else {
          throw SiteCheckError.tab
        }
        return try await load(target, id, initial)
      }
    }

    private func withTestPage<T>(
      make: () throws -> Page, load: (BrowserPage, String) async throws -> T
    ) async throws -> T {
      guard number == 1, sessionAtOpen == nil, !browser.separate, browser.active === page else {
        throw SiteCheckError.tab
      }
      let test = try make()
      browser.submit(test.url)
      await browser.drain()
      guard let target = browser.active, target !== page, !target.closed, target.url == test.url
      else { throw SiteCheckError.tab }
      let result: Result<T, Error>
      do {
        result = .success(try await load(target, test.id))
      } catch {
        result = .failure(error)
      }
      browser.select(page.tab)
      browser.close(target.tab, confirmed: true)
      await browser.drain()
      guard browser.active === page, !page.closed, target.closed else { throw SiteCheckError.tab }
      return try result.get()
    }

    var receivedIcon: Bool {
      guard let row = browser.side.item(page.tab), let icon = browser.icons.lookup(row),
        icon.width == 24, icon.height == 24, icon.bgra.count == 24 * 24 * 4
      else { return false }
      return icon.bgra.enumerated().allSatisfy { $0.element == ($0.offset % 4 == 3 ? 255 : 0) }
    }

    func accepts(_ value: Evidence, requests: UInt32) -> Bool {
      let fresh: UInt32 = restored ? 0 : 1
      guard requests == 1 || requests == 2 else { return false }
      if let sessionAtOpen, value.reusedSession != (sessionAtOpen ? requests : requests - 1) {
        return false
      }
      return value.ready == requests
        && value.stored == requests && value.leaks == 0 && value.fresh == fresh
        && value.restored == requests - fresh && value.reusedTab == requests - 1
    }

    func mismatch(_ value: Evidence, requests: UInt32) -> SiteCheckError {
      // Capture the first failed observation. Loading the page again would
      // read the values that the failed visit just wrote.
      .mismatch(observation(value, requests: requests))
    }

    func timedOut(_ value: Evidence, requests: UInt32) -> SiteCheckError {
      // Only test counters and state flags belong in a copied report. Never
      // include addresses, identifiers or WebKit error descriptions.
      .storageTimeout(
        observation(value, requests: requests)
          + " driver=\(page.driver != nil) committed=\(page.committed) loading=\(page.loading)"
          + " engineSeen=\(value.engineMajor != 0) controls=\(value.controls)"
          + " redirectStarts=\(value.redirectStarts) redirectHits=\(value.redirectHits)")
    }

    private func observation(_ value: Evidence, requests: UInt32) -> String {
      "visit=\(number) request=\(requests) ready=\(value.ready) stored=\(value.stored) "
        + "fresh=\(value.fresh) restored=\(value.restored) reusedTab=\(value.reusedTab) "
        + "reusedSession=\(value.reusedSession) leaks=\(value.leaks) \(value.storageDetails)"
    }
  }

  enum SiteCheckError: Error {
    case space, retained, store, tab, page, timeout, forward, cleanup, origin, busy, restart
    case mismatch(String), storageTimeout(String)
  }

  private func filterOutcome(_ value: FilterOutcome) -> String {
    switch value {
    case .blocked: return "Blocked"
    case .allowed: return "Allowed"
    case .directAllowed: return "Only the direct request got through"
    case .redirectAllowed: return "Only the redirected request got through"
    case .waiting: return "Incomplete"
    case .unavailable: return "Unavailable"
    case .invalid: return "Inconclusive"
    }
  }

  private func checkExplanation(_ error: Error) -> String {
    guard let error = error as? SiteCheckError else { return "The test couldn’t finish." }
    switch error {
    case .space: return "The browser couldn’t switch Spaces."
    case .retained: return "The previous Space was still in use five seconds after locking."
    case .store: return "The browser used an unexpected site data store."
    case .tab: return "A tab didn’t open or close as expected."
    case .page: return "WebKit couldn’t load the test page."
    case .timeout: return "The page didn’t report its results within 45 seconds."
    case .storageTimeout(let details):
      return "\(checkExplanation(SiteCheckError.timeout))\n\(details)"
    case .forward: return "Couldn’t confirm that Forward shared the separate visit."
    case .mismatch(let details): return "The site data didn’t match the expected values.\n\(details)"
    case .cleanup: return "WebKit couldn’t remove a test store."
    case .origin: return "The local test site couldn’t reopen on the same port."
    case .busy: return "A check is already running in another window."
    case .restart:
      return "Close Mellow Checks in the app switcher and reopen it within 30 minutes."
    }
  }

  @MainActor
  private func storageResult(_ action: SiteCheckStore.Action) -> String {
    switch action {
    case .regular:
      return "All 20 site data checks passed. The test stores were removed."
    case .save:
      return "Test data saved in five Spaces."
    case .verify:
      return "All five Spaces passed the restart check. The test stores were removed."
    case .discard:
      return "Test data cleared."
    }
  }

  /// Report only build information, visit counts and fixed outcomes. WebKit
  /// errors can contain the address of the test site or a profile path.
  @MainActor
  struct SiteCheckReport {
    let action: SiteCheckStore.Action
    let visit: Int
    let icons: Int
    let failure: Error?
    let form: Result<FormStatus, Error>?
    let filters: Result<FilterReport, Error>?
    var missingIcons: [Int] = []

    func text(tablet: Bool, webKit: String) -> String {
      let system = ProcessInfo.processInfo.operatingSystemVersion
      let os = tablet ? "iPadOS" : "iOS"
      var lines = [
        "Mellow Checks · \(os) \(system.majorVersion).\(system.minorVersion).\(system.patchVersion)",
        "Build \(buildLabel()) · \(webKit)", "",
      ]
      if let failure {
        lines.append(checkExplanation(failure))
      } else {
        lines.append(storageResult(action))
      }
      if action != .discard {
        let total = action == .regular ? 20 : 5
        lines.append("Visits · \(visit) of \(total) · Test icons · \(icons)")
        if !missingIcons.isEmpty {
          lines.append("Missing test icons on visits · " + missingIcons.map(String.init).joined(separator: ", "))
        }
      }
      if action == .regular {
        switch form {
        case .success(.passed): lines.append("Form privacy · Passed")
        case .success(.sharedResult):
          lines.append(
            "Form privacy · The engine marked the receipt for sharing or the shared tab changed during the form check."
          )
        case .failure(let error): lines.append("Form privacy · \(checkExplanation(error))")
        default: lines.append("Form privacy · Incomplete")
        }
        switch filters {
        case .success(let report):
          lines.append("Page requests · \(filterOutcome(report.scripts))")
          lines.append("Service worker requests · \(filterOutcome(report.worker))")
        case .failure(let error): lines.append("Blocking · \(checkExplanation(error))")
        case nil: lines.append("Blocking · Incomplete")
        }
      }
      return lines.joined(separator: "\n")
    }
  }

  struct SiteFixtures: Codable, Equatable {
    let port: UInt16
    let ordinary: String
    let another: String
    let first: String
    let second: String
    let secret: String
    let stores: [UUID]

    var valid: Bool {
      let ids = [ordinary, another, first, second, secret]
      return port >= 1024 && Set(ids).count == 5 && stores.count == 4 && Set(stores).count == 4
        && ids.allSatisfy { UUID(uuidString: $0)?.uuidString.lowercased() == $0 }
    }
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
    private var port: UInt16?
    private var visited = Set<UUID>()
    /// WebKit gives this store no identifier. Only the unlocked window
    /// that created it can keep its site data.
    private weak var temporary: Browsing?
    private var record: ((UUID) throws -> Void)?
    private let load: (SiteVisit) async throws -> Void
    private let erase: (UUID) async throws -> Void

    private init(
      root: Session,
      directory: URL,
      erase: @escaping (UUID) async throws -> Void,
      load: @escaping (SiteVisit) async throws -> Void
    ) throws {
      let browser = Browsing(
        session: root,
        folders: PageFilters.Folders(data: directory, shipped: Bundle.main.bundleURL))
      guard let access = browser.access else { throw SiteCheckError.space }
      self.ordinary = browser
      self.spaces = access
      self.load = load
      self.erase = erase
    }

    static func run(
      record: ((UUID) throws -> Void)? = nil,
      erase: @escaping (UUID) async throws -> Void,
      load: @escaping (SiteVisit) async throws -> Void
    ) async throws {
      let directory = FileManager.default.temporaryDirectory.appendingPathComponent(
        UUID().uuidString)
      defer { try? FileManager.default.removeItem(at: directory) }
      let root = try Session.open(directory: directory.path, profile: nil)
      let test = try SiteDataCheck(root: root, directory: directory, erase: erase, load: load)
      test.record = record
      let result: Result<Void, Error>
      do {
        try await test.exercise()
        result = .success(())
      } catch {
        result = .failure(error)
      }
      test.ordinary.dispose()
      // Only remove IDs we allocated in this run. The default WebKit
      // store and every pre-existing named store are out of scope.
      var clean = true
      for id in test.stores.keys where !test.retired.contains(id) {
        do { try await erase(id) } catch { clean = false }
      }
      try result.get()
      guard clean else { throw SiteCheckError.cleanup }
    }

    static func restart(
      directory: URL, saved: SiteFixtures?,
      record: @escaping (UUID) throws -> Void,
      load: @escaping (SiteVisit) async throws -> Void
    ) async throws -> SiteFixtures {
      guard saved?.valid != false else { throw SiteCheckError.store }
      let root = try Session.open(directory: directory.path, profile: nil)
      let test = try SiteDataCheck(
        root: root, directory: directory, erase: { _ in throw SiteCheckError.cleanup }, load: load)
      defer { test.ordinary.dispose() }
      test.port = saved?.port ?? 0
      test.record = record
      if let saved {
        for (slot, store) in saved.stores.enumerated() {
          test.stores[store] = UInt8(slot)
        }
      }
      return try await test.exerciseRestart(saved)
    }

    private func exerciseRestart(_ saved: SiteFixtures?) async throws -> SiteFixtures {
      let firstRegular = saved?.ordinary ?? ordinary.side.spaceId
      ordinary.choose(firstRegular)
      await ordinary.drain()
      guard ordinary.side.spaceId == firstRegular else { throw SiteCheckError.space }
      try await visit(0, restored: saved != nil)
      let other = try saved?.another ?? ordinary.session.createSpace(title: "Plans")
      ordinary.refresh()
      ordinary.choose(other)
      await ordinary.drain()
      guard ordinary.side.spaceId == other, other != firstRegular else {
        throw SiteCheckError.space
      }
      try await visit(0, restored: true)

      let a = try await isolated(saved?.first)
      try await visit(1, restored: saved != nil)
      let b = try await isolated(saved?.second)
      guard b != a else { throw SiteCheckError.space }
      try await visit(2, restored: saved != nil)
      let secret = try await protected(saved?.secret)
      try await visit(3, restored: saved != nil)
      let result = SiteFixtures(
        port: port ?? 0, ordinary: firstRegular, another: other, first: a, second: b,
        secret: secret, stores: stores.sorted { $0.value < $1.value }.map(\.key))
      guard result.valid, saved == nil || result == saved else { throw SiteCheckError.store }
      return result
    }

    private func open(_ slot: UInt8) throws -> Page {
      let session = ordinary.session
      guard let port else { return try session.storagePage(slot: slot) }
      guard let page = try? session.restartPage(slot: slot, port: port),
        let actual = URL(string: page.url)?.port, let number = UInt16(exactly: actual),
        number >= 1024, port == 0 || port == number
      else { throw SiteCheckError.origin }
      self.port = number
      return page
    }

    private func visit(_ slot: UInt8, restored: Bool) async throws {
      try Task.checkCancellation()
      guard let browser = spaces.current else { throw SiteCheckError.store }
      var seen = false
      if let store = browser.dataStore {
        guard !retired.contains(store), restored ? stores[store] == slot : stores[store] == nil
        else { throw SiteCheckError.store }
        stores[store] = slot
        seen = !visited.insert(store).inserted
        if !seen { try record?(store) }
      } else {
        // Only a protected Space without saved site data has no identifier.
        // The same window must find its data. A new one must start empty.
        guard browser.protectedSpace, port == nil, restored == (temporary === browser) else {
          throw SiteCheckError.store
        }
        temporary = browser
      }
      let probe = try open(slot)
      browser.submit(probe.url)
      await browser.drain()
      guard let page = browser.active, page.url == probe.url, !page.closed else {
        throw SiteCheckError.tab
      }
      count += 1
      try await load(
        SiteVisit(
          number: count, probe: probe, browser: browser,
          page: page, origin: ordinary.session, restored: restored,
          sessionAtOpen: port == nil ? nil : seen))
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
    private func protected(
      _ id: String? = nil, remember: Bool = true, parked: Bool = false
    ) async throws -> String {
      try main()
      let password = "Field notes for an offline device check"
      let entry = ordinary.session.protectedSpaces().first { $0.id == id }
      guard id == nil || entry != nil else { throw SiteCheckError.space }
      spaces.start(entry)
      if parked {
        // A Space that is still unlocked returns without a password prompt.
        guard let id, spaces.prompt == nil, spaces.child?.session.partitionId() == id else {
          throw SiteCheckError.space
        }
        return id
      }
      guard let prompt = spaces.prompt else { throw SiteCheckError.space }
      if id == nil {
        prompt.password = password
        await spaces.submit(prompt)
        prompt.rememberSites = remember
      }
      prompt.password = password
      await spaces.submit(prompt)
      guard let child = spaces.child, let actual = child.session.partitionId(),
        id == nil || id == actual
      else { throw SiteCheckError.space }
      guard id != nil || remember || child.dataStore == nil else { throw SiteCheckError.store }
      return actual
    }

    private func lockCurrent() throws {
      guard let browser = spaces.current, browser !== ordinary else { throw SiteCheckError.space }
      spaces.lock(browser)
      guard spaces.current === ordinary else { throw SiteCheckError.space }
    }

    private func lockForReopen() async throws {
      // The next step immediately reopens this Space. SwiftUI can still hold the
      // previous WebSurface until it renders the removal. The core deliberately
      // refuses to reopen a Space while its previous session is in use.
      let inUse = { [weak session = spaces.current?.session] in session != nil }
      try lockCurrent()
      let deadline = ContinuousClock.now.advanced(by: .seconds(5))
      while inUse() {
        guard ContinuousClock.now < deadline else { throw SiteCheckError.retained }
        try await Task.sleep(for: .milliseconds(16))
      }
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
      try await lockForReopen()
      try await isolated(a)
      try await visit(1, restored: true)
      try await clear(1)
      try await isolated(b)
      try await visit(2, restored: true)

      let secret = try await protected()
      try await visit(3, restored: false)
      try await visit(3, restored: true)
      try await lockForReopen()
      try await protected(secret)
      try await visit(3, restored: true)
      try await clear(3)

      // Without the local choice to keep site data, a protected Space has
      // no named store. Only WebKit can show that this store outlives its
      // last tab and a visit to another Space, and that locking ends it.
      let brief = try await protected(remember: false)
      guard brief != secret else { throw SiteCheckError.space }
      try await visit(4, restored: false)
      try await visit(4, restored: true)
      try await protected(brief, parked: true)
      try await visit(4, restored: true)
      try await lockForReopen()
      try await protected(brief)
      try await visit(4, restored: false)
      try lockCurrent()

      try main()
      try await visit(0, restored: true)
      try await clear(0)
      try await isolated(b)
      try await visit(2, restored: true)
    }
  }
#endif

#if MELLOW_SITE_CHECK && os(iOS)
  import SwiftUI
  import UIKit
  import UniformTypeIdentifiers

  @MainActor
  struct SiteDataCheckView: View {
    @Environment(\.scenePhase) private var scene
    @State private var active: (page: BrowserPage, browser: Browsing)?
    @State private var filters: Result<FilterReport, Error>?
    @State private var form: Result<FormStatus, Error>?
    @State private var visit = 0
    @State private var icons = 0
    @State private var missingIcons: [Int] = []
    @State private var total = 20
    @State private var status = "Preparing the local site…"
    @State private var result: SiteCheckStore.Action?
    @State private var running = false
    @State private var phase: SiteCheckPhase?
    @State private var failure: String?
    @State private var started = false
    @State private var report: String?
    @State private var copied = false
    private let store: SiteCheckStore = {
      #if targetEnvironment(simulator)
        let run = ProcessInfo.processInfo.environment["MELLOW_SITE_CHECK_RUN"]
        return SiteCheckStore(
          parent: .applicationSupportDirectory,
          simulatorRun: run.flatMap(SiteCheckStore.SimulatorRun.init(rawValue:)))
      #else
        return SiteCheckStore(parent: .applicationSupportDirectory)
      #endif
    }()

    var body: some View {
      NavigationStack {
        VStack(alignment: .leading, spacing: 14) {
          Label("WebKit", systemImage: "safari")
            .font(.headline)
          if visit > 0 {
            ProgressView(value: Double(visit), total: Double(total))
            Text(status).monospacedDigit()
              .accessibilityIdentifier("site-check.visits.\(visit)-of-\(total)")
            Text("Test icon loaded in \(icons) of \(total) tabs.")
              .font(.footnote).foregroundStyle(.secondary).monospacedDigit()
              .accessibilityIdentifier(iconIdentifier)
          } else if running {
            ProgressView(status)
          }
          if let active {
            WebSurface(page: active.page, browser: active.browser)
              .id(active.page.key)
              .allowsHitTesting(false)
              .clipShape(RoundedRectangle(cornerRadius: 12))
          } else if !running {
            ScrollView {
              VStack(alignment: .leading, spacing: 16) {
                if let failure {
                  Label(failure, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange)
                    .accessibilityIdentifier("site-check.failure")
                } else if let result {
                  Label(storageResult(result), systemImage: "checkmark.circle")
                    .foregroundStyle(.green)
                    .accessibilityIdentifier("site-check.result.\(result.rawValue)")
                }
                if let form {
                  switch form {
                  case .success(.passed):
                    Label(
                      "Back kept the original receipt on this device. Forward shared the separate visit to the same address.",
                      systemImage: "checkmark.circle"
                    ).foregroundStyle(.green)
                      .accessibilityIdentifier("site-check.form.passed")
                  case .success(.sharedResult):
                    Text(
                      "The engine marked the receipt for sharing or the shared tab changed during the form check."
                    )
                    .foregroundStyle(.orange)
                  case .success:
                    Text("Couldn’t complete the form check.").foregroundStyle(.orange)
                  case .failure(let error):
                    Text("Form privacy check failed. \(checkExplanation(error))")
                      .foregroundStyle(.orange)
                  }
                }
                if let filters {
                  switch filters {
                  case .success(let report):
                    LabeledContent("Page requests", value: filterOutcome(report.scripts))
                      .accessibilityIdentifier("site-check.page.\(filterOutcome(report.scripts))")
                    LabeledContent("Service worker requests", value: filterOutcome(report.worker))
                      .accessibilityIdentifier("site-check.worker.\(filterOutcome(report.worker))")
                  case .failure(let error):
                    Text("Blocking check failed. \(checkExplanation(error))")
                      .foregroundStyle(.orange)
                  }
                }
                if let report {
                  Button(copied ? "Results copied" : "Copy results") {
                    UIPasteboard.general.setItems(
                      [[UTType.utf8PlainText.identifier: report]],
                      options: [.localOnly: true, .expirationDate: Date(timeIntervalSinceNow: 120)])
                    copied = true
                  }
                }
                options
              }
              .frame(maxWidth: .infinity, alignment: .leading)
            }
          } else {
            Spacer()
          }
        }
        .padding()
        .navigationTitle("Site data check")
      }
      .task { await start() }
      .onChange(of: scene) { _, state in
        // Match the browser window when a web view mounted while inactive.
        active?.browser.present(state == .active)
      }
    }

    private var iconIdentifier: String {
      let count = "site-check.icons.\(icons)-of-\(total)"
      guard !missingIcons.isEmpty else { return count }
      return count + ".missing-" + missingIcons.map(String.init).joined(separator: "-")
    }

    @ViewBuilder private var options: some View {
      switch phase {
      case .start:
        if result != nil {
          Text("Check after a restart").font(.headline)
          Text(
            "Save test data in five Spaces. After you reopen Mellow Checks, you can check what WebKit kept in each Space."
          )
          Button("Save test data") { Task { await run(.save) } }.buttonStyle(.borderedProminent)
        }
        Button("Run the 20 checks again") { Task { await run(.regular) } }
      case .closeApp:
        Text(
          "Close Mellow Checks in the app switcher. Reopen it within 30 minutes and tap Check saved data."
        )
      case .ready:
        Text(
          "WebKit should keep saved cookies, local storage and IndexedDB in the same Spaces. Session cookies and session storage should be gone."
        )
        Button("Check saved data") { Task { await run(.verify) } }.buttonStyle(.borderedProminent)
      case .interrupted:
        Text("The last check didn’t finish. Clear its test data before starting over.")
      case .expired:
        Text("The 30-minute limit has passed. Clear the saved test data and start again.")
      case nil:
        EmptyView()
      }
      if let phase, phase != .start {
        Button("Clear test data", role: .destructive) { Task { await run(.discard) } }
      }
    }

    private func start() async {
      guard !started else { return }
      started = true
      guard Bundle.main.bundleIdentifier?.hasSuffix(".checks") == true else {
        failure = "The test app needs a separate bundle identifier ending in .checks."
        return
      }
      do {
        phase = try await store.prepare { id in
          try await Browsing.removeWebKitStore(id)
        }
        if phase == .start { await run(.regular) }
      } catch {
        failure = checkExplanation(error)
      }
    }

    private func run(_ action: SiteCheckStore.Action) async {
      guard !running, Bundle.main.bundleIdentifier?.hasSuffix(".checks") == true else { return }
      running = true
      defer { running = false }
      total = action == .regular ? 20 : 5
      visit = 0
      icons = 0
      missingIcons = []
      result = nil
      report = nil
      copied = false
      var storageFailure: Error?
      filters = nil
      form = nil
      failure = nil
      status = action == .discard ? "Removing test data…" : "Preparing the local site…"
      do {
        try await store.run(action) { id in
          try await Browsing.removeWebKitStore(id)
        } load: { sample in
          if action == .regular, sample.number == 1 {
            await checkFilters(sample)
            try Task.checkCancellation()
            await checkForm(sample)
            try Task.checkCancellation()
          }
          visit = sample.number
          active = (sample.page, sample.browser)
          defer { active = nil }
          let expected = sample.restored ? "Saved site data" : "No saved site data"
          status = "Visit \(visit) of \(total) · \(expected)"
          try await verify(sample, requests: 1)
          status = "Visit \(visit) of \(total) · Reload"
          guard let driver = sample.page.driver else { throw SiteCheckError.page }
          driver.reload()
          try await verify(sample, requests: 2)
          // Collect icon results independently so a decoding problem cannot
          // hide a failure in a later storage or lock check.
          let deadline = ContinuousClock.now.advanced(by: .seconds(4))
          while !sample.receivedIcon && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(50))
          }
          if sample.receivedIcon {
            icons += 1
          } else {
            missingIcons.append(sample.number)
          }
        }
        result = action
        status = "Site data check complete"
      } catch {
        storageFailure = error
        failure = checkExplanation(error)
      }
      report = SiteCheckReport(
        action: action, visit: visit, icons: icons, failure: storageFailure, form: form,
        filters: filters, missingIcons: missingIcons
      ).text(tablet: UIDevice.current.userInterfaceIdiom == .pad, webKit: WebKitRuntime.current)
      phase = try? store.phase()
    }

    private func checkFilters(_ sample: SiteVisit) async {
      status = "Checking ad and tracker blocking…"
      do {
        let report = try await sample.checkFilters { page, id in
          active = (page, sample.browser)
          defer { active = nil }
          // The first request waits for WebKit to compile the entire rule
          // list on a cold install. Bound startup separately from the page's
          // reporting window, which starts once WebKit commits the page.
          let startup = ContinuousClock.now.advanced(by: .seconds(180))
          while !page.committed {
            try Task.checkCancellation()
            guard page.failure == nil, !page.closed, ContinuousClock.now < startup else {
              throw SiteCheckError.page
            }
            try await Task.sleep(for: .milliseconds(50))
          }
          let deadline = ContinuousClock.now.advanced(by: .seconds(45))
          while ContinuousClock.now < deadline {
            try Task.checkCancellation()
            guard page.failure == nil, !page.closed,
              let value = sample.origin.filterReport(id: id)
            else { throw SiteCheckError.page }
            if value.scripts != .waiting { return value }
            try await Task.sleep(for: .milliseconds(50))
          }
          throw SiteCheckError.timeout
        }
        filters = .success(report)
      } catch {
        filters = .failure(error)
      }
    }

    private func checkForm(_ sample: SiteVisit) async {
      status = "Checking form privacy…"
      do {
        let outcome = try await sample.checkForm { page, id, initial in
          active = (page, sample.browser)
          defer { active = nil }
          let deadline = ContinuousClock.now.advanced(by: .seconds(45))
          // Whether the latest sample showed the second visit without a share.
          var unconfirmed = false
          while ContinuousClock.now < deadline {
            try Task.checkCancellation()
            await sample.browser.drain()
            guard page.failure == nil, !page.closed, sample.browser.active === page else {
              throw SiteCheckError.page
            }
            if page.committed && !page.loading {
              let stage = sample.origin.formProgress(
                id: id, initial: initial, visible: page.url, shareable: page.shareable)
              unconfirmed = stage == .forwardUnconfirmed
              switch stage {
              case .passed, .sharedResult, .invalid: return stage
              case .loading: break
              case .submitting: status = "Checking the receipt after a redirect"
              case .reviewing: status = "Checking the receipt’s second address"
              case .following: status = "Following an ordinary link"
              case .history, .forwardUnconfirmed: status = "Checking Back and Forward"
              }
            }
            try await Task.sleep(for: .milliseconds(35))
          }
          throw unconfirmed ? SiteCheckError.forward : SiteCheckError.timeout
        }
        form = .success(outcome)
      } catch {
        form = .failure(error)
      }
    }

    private func verify(_ sample: SiteVisit, requests: UInt32) async throws {
      let deadline = ContinuousClock.now.advanced(by: .seconds(45))
      var last: Evidence?
      while ContinuousClock.now < deadline {
        try Task.checkCancellation()
        guard sample.page.failure == nil, !sample.page.closed,
          let value = sample.origin.evidence(id: sample.probe.id)
        else { throw SiteCheckError.page }
        if value.ready >= requests && !sample.page.loading {
          guard sample.accepts(value, requests: requests) else {
            throw sample.mismatch(value, requests: requests)
          }
          return
        }
        last = value
        try await Task.sleep(for: .milliseconds(35))
      }
      if let last { throw sample.timedOut(last, requests: requests) }
      throw SiteCheckError.timeout
    }
  }
#endif
