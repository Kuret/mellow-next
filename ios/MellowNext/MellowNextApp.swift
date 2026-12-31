import SwiftUI
import UniformTypeIdentifiers
import WebKit

@main
struct MellowNextApp: App {
  // WebKit can still be committing localStorage when the last Space closes.
  // Register an unused, in-memory store before WebKit starts its network
  // process so it can finish closing the last session. This store never
  // receives a page, and locking still releases the Space's own store.
  private static let networkLifetime = WKWebsiteDataStore.nonPersistent()

  init() {
    _ = Self.networkLifetime
  }

  var body: some Scene {
    #if MELLOW_SITE_CHECK
      WindowGroup {
        #if targetEnvironment(simulator)
          if BrowserCheck.directory != nil { AppleBrowser() } else { SiteDataCheckView() }
        #else
          SiteDataCheckView()
        #endif
      }
    #else
      WindowGroup { AppleBrowser() }
    #endif
  }
}

@MainActor
final class Lab: ObservableObject {
  @Published var sidebar: Sidebar?
  @Published var message: String?
  @Published var covered = false
  private(set) var session: Session?
  private let writes = DispatchQueue(label: "app.mellownext.lab.storage", qos: .userInitiated)
  private var revision: UInt64 = 0
  private var touched = ContinuousClock.now
  private let directory = URL.applicationSupportDirectory.appending(path: "MellowNext")
  private var profile: URL { directory.appending(path: "paired.mellow.json") }

  init() {
    do {
      try FileManager.default.createDirectory(at: self.directory, withIntermediateDirectories: true)
      try FileManager.default.setAttributes(
        [.protectionKey: FileProtectionType.complete], ofItemAtPath: self.directory.path)
      var directory = self.directory
      var values = URLResourceValues()
      values.isExcludedFromBackup = true
      try directory.setResourceValues(values)
      try connect()
    } catch { message = "Could not open this test profile." }
  }

  private func connect() throws {
    let path = FileManager.default.fileExists(atPath: profile.path) ? profile.path : nil
    let client = try Session.open(directory: directory.path, profile: path)
    session = client
    revision = 0
    refresh()
  }

  func pair(_ result: Result<URL, Error>) {
    do {
      let url = try result.get()
      let scoped = url.startAccessingSecurityScopedResource()
      defer { if scoped { url.stopAccessingSecurityScopedResource() } }
      guard !FileManager.default.fileExists(atPath: profile.path) else { return }
      let file = try FileHandle(forReadingFrom: url)
      defer { try? file.close() }
      var data = Data()
      while data.count < 16384, let chunk = try file.read(upToCount: 16384 - data.count),
        !chunk.isEmpty
      {
        data.append(chunk)
      }
      defer { data.resetBytes(in: data.startIndex..<data.endIndex) }
      guard !data.isEmpty, data.count < 16384 else {
        message = "Choose a Mellow Next test profile."
        return
      }
      session = try Session.importProfile(directory: directory.path, data: data)
      revision = 0
      if covered {
        try session?.lock()
      } else {
        touch()
        refresh()
      }
    } catch { message = "Could not import this test profile." }
  }

  func touch() { touched = .now }

  func refresh() {
    guard let session, !covered else { return }
    if touched.duration(to: .now) >= .seconds(300) {
      lock()
      return
    }
    let current = session.revision()
    if current != revision {
      sidebar = session.sidebar()
      revision = current
    }
  }

  func edit(_ action: Action, _ id: String = "", value: String = "") {
    guard !covered, let session else { return }
    touch()
    let rename: RenameTicket?
    do {
      rename = action == .rename ? try session.beginRename(space: false, target: id) : nil
    } catch {
      message = (error as? LabError)?.userMessage ?? "Could not save this edit."
      return
    }
    writes.async { [weak self] in
      let result = Result {
        if let rename {
          try rename.save(title: value)
        } else {
          _ = try session.perform(action: action, selected: id, value: value)
        }
      }
      DispatchQueue.main.async { [weak self] in
        guard let self, self.session === session, !self.covered else { return }
        if case .failure(let error) = result {
          self.message = (error as? LabError)?.userMessage ?? "Could not save this edit."
        }
        self.refresh()
      }
    }
  }

  func lock() {
    guard !covered else { return }
    covered = true
    sidebar = nil
    try? session?.lock()
  }

  func unlock() {
    guard let session else { return }
    do {
      if session.sidebar().locked { try session.unlock() }
      revision = 0
      touch()
      covered = false
      refresh()
    } catch { message = "Could not unlock this test Space." }
  }
}

struct RootView: View {
  @ObservedObject var lab: Lab
  @Environment(\.scenePhase) private var phase
  @State private var importing = false
  @State private var showPages = false
  @State private var loaded: [LoadedPane] = []
  @State private var pageIDs: [String: String] = [:]
  @State private var name = ""
  @State private var editing: String?

  var body: some View {
    Group {
      if lab.covered {
        VStack(spacing: 20) {
          Image(systemName: "lock.fill").font(.largeTitle).foregroundStyle(.tint)
          Text("Test Space locked").font(.title2.bold())
          Button("Unlock test Space", action: lab.unlock).buttonStyle(.borderedProminent)
        }
      } else if let sidebar = lab.sidebar, let session = lab.session {
        NavigationStack {
          VStack(spacing: 0) {
            HStack {
              Circle().fill(sidebar.connected ? .green : .orange).frame(width: 8, height: 8)
              Text(sidebar.status)
              if sidebar.pending > 0 { Text("· \(sidebar.pending) pending") }
              Spacer()
              Text("#\(sidebar.sequence)  \(sidebar.trace)").monospaced()
            }
            .font(.footnote.weight(.medium)).padding()
            .background(Color(red: 0.86, green: 0.93, blue: 0.85))
            if showPages {
              EngineView(
                session: session, tabs: loaded, pageIDs: $pageIDs,
                swap: loaded.isSharedSplit ? { lab.edit(.swap, loaded[0].id) } : nil)
            } else {
              tabs(sidebar)
            }
          }
          .navigationTitle("Mellow")
          .navigationBarTitleDisplayMode(.inline)
          .toolbar {
            ToolbarItem(placement: .topBarLeading) {
              Button(showPages ? "Tabs" : "Engines") {
                loaded = []
                pageIDs = [:]
                showPages.toggle()
              }
            }
            ToolbarItem(placement: .topBarTrailing) {
              Button("Lock", action: lab.lock)
            }
          }
        }
      } else {
        Text("No test profile available.")
      }
    }
    .simultaneousGesture(DragGesture(minimumDistance: 0).onChanged { _ in lab.touch() })
    .task {
      while !Task.isCancelled {
        if phase == .active { lab.refresh() }
        try? await Task.sleep(for: .milliseconds(16))
      }
    }
    .onChange(of: phase) { _, next in
      if next != .active { lab.lock() }
    }
    .onChange(of: lab.covered) { _, covered in
      if covered {
        editing = nil
        name = ""
        showPages = false
        loaded = []
        pageIDs = [:]
      }
    }
    .onChange(of: lab.sidebar?.rows) { _, rows in
      guard !loaded.isEmpty, let rows, let session = lab.session else { return }
      loaded = loaded.reconcile(rows) { tab in
        guard let id = pageIDs[tab] else { return false }
        return (session.evidence(id: id)?.keystrokes ?? 0) > 0
      }
      if loaded.isEmpty { showPages = false }
    }
    .fileImporter(isPresented: $importing, allowedContentTypes: [.json], onCompletion: lab.pair)
    .alert(
      "Rename", isPresented: Binding(get: { editing != nil }, set: { if !$0 { editing = nil } })
    ) {
      TextField("Name", text: $name)
      Button("Save") { if let id = editing { lab.edit(.rename, id, value: name) } }
      Button("Cancel", role: .cancel) {}
    }
    .alert(
      "Mellow Next",
      isPresented: Binding(get: { lab.message != nil }, set: { if !$0 { lab.message = nil } })
    ) {
      Button("OK") {}
    } message: {
      Text(lab.message ?? "")
    }
  }

  private func tabs(_ sidebar: Sidebar) -> some View {
    List {
      Section {
        Button {
          lab.edit(.newTab)
        } label: {
          Label("New tab", systemImage: "plus")
        }
        Button {
          lab.edit(.newFolder)
        } label: {
          Label("New folder", systemImage: "folder.badge.plus")
        }
      }
      Section("Test Space") {
        ForEach(sidebar.rows, id: \.id) { row in
          HStack {
            Image(systemName: row.folder ? "folder" : row.split ? "rectangle.split.2x1" : "globe")
            VStack(alignment: .leading) {
              Text(row.title).lineLimit(1)
              if row.recovered { Text("Recovered").font(.caption) }
              if !row.folder && row.requested != "Inherit" {
                Text("Requested \(row.requested)").font(.caption).foregroundStyle(.secondary)
              }
            }
            Spacer()
            Menu {
              Button("Rename") {
                name = row.title
                editing = row.id
              }
              Button("Move up") { lab.edit(.moveUp, row.id) }
              Button("Move down") { lab.edit(.moveDown, row.id) }
              Button("Move into folder above") { lab.edit(.nest, row.id) }
              Button("Move out of folder") { lab.edit(.outdent, row.id) }
              if !row.folder {
                Button("Engine · \(row.tabEngine)") { lab.edit(.tabEngine, row.id) }
                Button(row.split ? "Remove split" : "Split with another tab") {
                  lab.edit(.split, row.id)
                }
                if row.split { Button("Swap panes") { lab.edit(.swap, row.id) } }
                Button("Test navigation") { lab.edit(.navigate, row.id) }
                Button(row.split ? "Load split" : "Load test page") {
                  if let ids = try? lab.session?.paneIds(selected: row.id) {
                    pageIDs = [:]
                    loaded = ids.prefix(2).compactMap { id in
                      sidebar.rows.first { $0.id == id }.map { LoadedPane(row: $0) }
                    }
                    showPages = !loaded.isEmpty
                  }
                }
              }
              Button(row.folder ? "Remove folder" : "Close tab", role: .destructive) {
                lab.edit(.close, row.id)
              }
            } label: {
              Label("Actions", systemImage: "ellipsis.circle").labelStyle(.iconOnly)
            }
          }
          .padding(.leading, CGFloat(min(row.depth, 5)) * 12)
        }
      }
      Section("Engine preferences") {
        Button(
          "Global · \(sidebar.globalEngine == "Inherit" ? "Platform default" : sidebar.globalEngine)"
        ) { lab.edit(.globalEngine) }
        Button("Space · \(sidebar.spaceEngine)") { lab.edit(.spaceEngine) }
        Text("This device uses WebKit. Your choices stay available on other devices.").font(
          .footnote)
      }
      Section {
        if sidebar.paired {
          Button(sidebar.status == "Offline" ? "Reconnect" : "Go offline") {
            lab.session?.setOnline(online: sidebar.status == "Offline")
          }
        } else {
          Button("Import test profile") { importing = true }
        }
        if sidebar.conflicts > 0 { Text("\(sidebar.conflicts) conflicts saved locally") }
      }
    }
  }
}
