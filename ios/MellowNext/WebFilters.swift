import CryptoKit
import WebKit

/// What one window attaches to its pages.
struct WebRuleState {
  var lists: [WKContentRuleList]?
  var own: (ids: [String], lists: [WKContentRuleList]) = ([], [])
  var revision: UInt64?
  var checked = Date.distantPast
  var refreshing: Task<Bool, Never>?
}

/// The compiled lists of this app, shared by every window. They hold public
/// lists and the rules of ordinary Spaces. WebKit compiles off the main
/// thread. The earlier set serves until every new list is ready.
@MainActor
final class WebRuleStore {
  static let shared = WebRuleStore()

  private struct Job {
    let digests: [String]
    let older: Task<Void, Never>
    let done: Task<Void, Never>
  }

  private var attached: (digests: [String], lists: [WKContentRuleList])?
  private var job: Job?
  /// Goes up when a complete new set is in place.
  private(set) var generation = 0

  func lists(_ files: [RuleFile]) async -> [WKContentRuleList]? {
    let digests = files.map(\.id)
    if attached?.digests != digests, job?.digests != digests { start(files, digests) }
    if let attached, attached.digests == digests { return attached.lists }
    await job?.older.value
    if let attached { return attached.lists }
    // Only the first start on a device gets here.
    await job?.done.value
    return attached?.lists
  }

  private func start(_ files: [RuleFile], _ digests: [String]) {
    guard let store = WKContentRuleListStore.default() else { return }
    let names = RuleSets.names(digests)
    let known = Task { await Self.known(store) }
    let older = Task {
      let complete = RuleSets.complete(await known.value)
      guard attached == nil, !complete.contains(names) else { return }
      for set in complete {
        if let lists = await Self.load(set, from: store) {
          if attached == nil { attached = ([], lists) }
          return
        }
      }
    }
    let done = Task {
      await older.value
      var lists = [WKContentRuleList]()
      for (file, name) in zip(files, names) {
        var list = await Self.look(name, in: store)
        if list == nil, let json = await Self.read(file) {
          list = await Self.compile(json, as: name, in: store)
        }
        guard let list else {
          // Keep what is attached. The next change of the lists tries again.
          if job?.digests == digests { job = nil }
          return
        }
        lists.append(list)
      }
      guard job?.digests == digests else { return }
      attached = (digests, lists)
      job = nil
      generation += 1
      for name in RuleSets.surplus(await known.value, keeping: names) {
        store.removeContentRuleList(forIdentifier: name) { _ in }
      }
    }
    job = Job(digests: digests, older: older, done: done)
  }

  private static func known(_ store: WKContentRuleListStore) async -> [String] {
    await withCheckedContinuation { next in
      store.getAvailableContentRuleListIdentifiers { next.resume(returning: $0 ?? []) }
    }
  }

  private static func load(
    _ names: [String], from store: WKContentRuleListStore
  ) async -> [WKContentRuleList]? {
    var lists = [WKContentRuleList]()
    for name in names {
      guard let list = await look(name, in: store) else { return nil }
      lists.append(list)
    }
    return lists
  }

  private static func look(
    _ name: String, in store: WKContentRuleListStore
  ) async -> WKContentRuleList? {
    await withCheckedContinuation { next in
      store.lookUpContentRuleList(forIdentifier: name) { list, _ in next.resume(returning: list) }
    }
  }

  private static func compile(
    _ json: String, as name: String, in store: WKContentRuleListStore
  ) async -> WKContentRuleList? {
    await withCheckedContinuation { next in
      store.compileContentRuleList(forIdentifier: name, encodedContentRuleList: json) { list, _ in
        next.resume(returning: list)
      }
    }
  }

  private static func read(_ file: RuleFile) async -> String? {
    await Task.detached(priority: .userInitiated) {
      guard let data = try? Data(contentsOf: URL(fileURLWithPath: file.path)),
        SHA256.hash(data: data).map({ String(format: "%02x", $0) }).joined() == file.id
      else { return nil }
      return String(data: data, encoding: .utf8)
    }.value
  }

  // MARK: The rules of one Space

  private static var ownFolder: URL {
    FileManager.default.temporaryDirectory.appending(path: "own-rules")
  }

  /// Call once at launch, before a Space can open. A crash can leave a folder.
  static func cleanUp() {
    try? FileManager.default.removeItem(at: ownFolder)
  }

  /// WebKit can only compile into a folder. An open list keeps working
  /// without its file, so this one is gone again before a page uses it.
  static func own(_ rules: [PrivateRuleList]) async -> [WKContentRuleList]? {
    guard !rules.isEmpty else { return [] }
    let folder = ownFolder.appending(path: UUID().uuidString)
    do {
      try FileManager.default.createDirectory(
        at: folder, withIntermediateDirectories: true,
        attributes: [.protectionKey: FileProtectionType.complete])
    } catch { return nil }
    defer { try? FileManager.default.removeItem(at: folder) }
    guard let store = WKContentRuleListStore(url: folder) else { return nil }
    var lists = [WKContentRuleList]()
    for rule in rules {
      guard let list = await compile(rule.json, as: rule.id, in: store) else { return nil }
      lists.append(list)
    }
    return lists
  }
}

extension PageFilters {
  /// The lists for a new document. Waits only for the very first set.
  func lists(_ space: String) async -> [WKContentRuleList]? {
    if rules.lists == nil || rules.revision != session.revision() { _ = await refresh(space) }
    return rules.lists
  }

  /// Ask again now and then: a download can finish without any change here.
  func poll(_ space: String) {
    guard !closed, Date.now.timeIntervalSince(rules.checked) > 5 else { return }
    rules.checked = .now
    Task { _ = await refresh(space) }
  }

  func refresh(_ space: String) async -> Bool {
    if let running = rules.refreshing {
      _ = await running.value
      if rules.revision == session.revision() { return rules.lists != nil }
    }
    let task = Task { await load(space) }
    rules.refreshing = task
    let loaded = await task.value
    if rules.refreshing == task { rules.refreshing = nil }
    return loaded
  }

  private func load(_ space: String) async -> Bool {
    let epoch = self.epoch
    guard let core = await open() else { return false }
    let revision = session.revision()
    let found = await Task.detached(priority: .userInitiated) {
      () -> (files: [RuleFile], own: [PrivateRuleList])? in
      guard core.prepare(space: space), let files = try? core.webkitFiles(space: space),
        !files.isEmpty, let own = try? core.webkitPrivateRules(space: space)
      else { return nil }
      return (files, own)
    }.value
    guard !closed, epoch == self.epoch else { return false }
    let before = WebRuleStore.shared.generation
    guard let found, let shared = await WebRuleStore.shared.lists(found.files) else {
      // An update that fails keeps the rules in use.
      if rules.lists == nil { state = .unusable }
      return rules.lists != nil
    }
    let ids = found.own.map(\.id)
    if rules.own.ids != ids {
      guard let lists = await WebRuleStore.own(found.own) else {
        if rules.lists == nil { state = .unusable }
        return rules.lists != nil
      }
      // Locked while WebKit was at work. Keep nothing.
      guard !closed, epoch == self.epoch else { return false }
      rules.own = (ids, lists)
    }
    guard epoch == self.epoch else { return false }
    rules.lists = shared + rules.own.lists
    if rules.revision != revision || before != WebRuleStore.shared.generation { changed() }
    rules.revision = revision
    state = .ready
    return true
  }
}

/// What one web view blocks. The decision about a response knows the final
/// address, and nothing of the new document has run yet. WebKit applies
/// changes to lists and scripts before it sees the answer.
@MainActor
final class WebFiltering: NSObject, WKScriptMessageHandlerWithReply {
  private static let world = WKContentWorld.world(name: "app.mellownext.blocking")
  private static func bundled(_ name: String) -> String? {
    guard let file = Bundle.main.url(forResource: name, withExtension: "js") else { return nil }
    return try? String(contentsOf: file, encoding: .utf8)
  }
  /// The document whose rules apply in a frame without its own address.
  private static let owner = bundled("frame") ?? "location"
  private static let names = bundled("names").map { "\($0)(\(owner));" }

  private let filters: PageFilters
  private weak var page: BrowserPage?
  private weak var controller: WKUserContentController?
  /// WebKit can only remove every script. These come back each time.
  private var fixed: [WKUserScript]
  private var attached: [WKContentRuleList] = []
  private var top = ""
  private var frames = Set<String>()
  private var active = false
  private var confirmed: String?

  private var space: String { page?.space ?? "" }

  init(
    _ page: BrowserPage, filters: PageFilters, controller: WKUserContentController,
    scripts: [WKUserScript]
  ) {
    self.page = page
    self.filters = filters
    self.controller = controller
    fixed = scripts
    super.init()
    if let code = Self.names { fixed.append(Self.script(code, in: Self.world)) }
    controller.addScriptMessageHandler(self, contentWorld: Self.world, name: "names")
    for script in fixed { controller.addUserScript(script) }
  }

  private static func document(_ code: String, in world: WKContentWorld) -> WKUserScript {
    script("(location => {\n\(code)\n})(\(owner));", in: world)
  }

  private static func script(_ code: String, in world: WKContentWorld) -> WKUserScript {
    WKUserScript(
      source: code, injectionTime: .atDocumentStart, forMainFrameOnly: false, in: world)
  }

  private static func plain(_ url: String) -> String {
    String(url.prefix(while: { $0 != "#" }))
  }

  /// The lists are in place before the view gets its first address.
  func ready() async -> Bool {
    guard let lists = await filters.lists(space), controller != nil else { return false }
    attach(lists)
    return true
  }

  private func attach(_ lists: [WKContentRuleList]) {
    guard let controller,
      lists.count != attached.count || !zip(lists, attached).allSatisfy({ $0 === $1 })
    else { return }
    controller.removeAllContentRuleLists()
    for list in lists { controller.add(list) }
    attached = lists
  }

  /// WebKit asks before the main frame sends a request or follows a
  /// redirect. True means that it must not.
  func stops(_ url: String) async -> Bool {
    if confirmed == url { return false }
    guard let core = await filters.open() else { return true }
    let space = self.space
    let verdict = await Task.detached(priority: .userInitiated) {
      core.check(space: space, url: url, source: "", top: url, kind: "document", method: "GET")
    }.value
    confirmed = nil
    guard case .stop = verdict else { return false }
    page?.stop(at: url)
    return true
  }

  func confirm(_ url: String) { confirmed = url }

  /// The main response. Prepare for the document that replaces this one.
  func document(_ url: String) async -> Bool {
    guard !(await stops(url)), let core = await filters.open(),
      let lists = await filters.lists(space), let controller
    else { return false }
    let space = self.space
    active = await Task.detached(priority: .userInitiated) {
      core.active(space: space, top: url)
    }.value
    attach(active ? lists : [])
    frames.removeAll()
    top = url
    controller.removeAllUserScripts()
    for script in fixed { controller.addUserScript(script) }
    await frame(url)
    return true
  }

  /// The response for any document in this page.
  func frame(_ url: String) async {
    guard active, frames.count < 128, frames.insert(Self.plain(url)).inserted,
      let core = await filters.open()
    else { return }
    let (space, top) = (self.space, self.top)
    let content = await Task.detached(priority: .userInitiated) {
      core.document(space: space, url: url, top: top)
    }.value
    guard let controller, self.top == top else { return }
    if !content.mainScript.isEmpty {
      controller.addUserScript(Self.document(content.mainScript, in: .page))
    }
    if !content.isolatedScript.isEmpty {
      controller.addUserScript(Self.document(content.isolatedScript, in: Self.world))
    }
  }

  /// The page cache restores a document without a response. Its scripts are
  /// still in place. Only the lists depend on the address.
  func committed(_ url: String) {
    confirmed = nil
    page?.stopped = nil
    guard Self.plain(top) != Self.plain(url) else { return }
    top = url
    frames.removeAll()
    // The saved settings answer this without reading a file.
    active = filters.page(space, url: url)?.on ?? true
    attach(active ? filters.rules.lists ?? attached : [])
  }

  func userContentController(
    _ userContentController: WKUserContentController, didReceive message: WKScriptMessage,
    replyHandler: @escaping @MainActor @Sendable (Any?, String?) -> Void
  ) {
    struct Names: Decodable, Sendable {
      let url: String
      let classes: [String]
      let ids: [String]
    }
    guard active, let text = message.body as? String, text.utf8.count <= 1 << 20,
      let names = try? JSONDecoder().decode(Names.self, from: Data(text.utf8)),
      names.classes.count <= 500, names.ids.count <= 500, frames.contains(names.url)
    else {
      // This ends the questions of the frame.
      replyHandler(nil, nil)
      return
    }
    let space = self.space
    Task { @MainActor [weak self] in
      guard let core = await self?.filters.open() else {
        replyHandler(nil, nil)
        return
      }
      let found = await Task.detached(priority: .userInitiated) {
        core.selectors(space: space, url: names.url, classes: names.classes, ids: names.ids)
      }.value
      replyHandler(found.map { "\($0){display:none!important}\n" }.joined(), nil)
    }
  }

  func detach() {
    controller?.removeScriptMessageHandler(forName: "names", contentWorld: Self.world)
    controller?.removeAllUserScripts()
    controller?.removeAllContentRuleLists()
    attached = []
    fixed = []
    controller = nil
    page = nil
  }
}
