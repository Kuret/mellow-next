import Network
import SwiftUI

@MainActor @Observable
private final class AppleProfile {
  var browser: Browsing?
  var busy = false
  var error: String?
  var tests = false
  private var incoming: String?

  nonisolated static func open(_ source: URL?, current: Session?) throws -> Session {
    var directory = URL.applicationSupportDirectory.appending(path: "Browser")
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    try FileManager.default.setAttributes(
      [.protectionKey: FileProtectionType.complete], ofItemAtPath: directory.path)
    var values = URLResourceValues()
    values.isExcludedFromBackup = true
    try directory.setResourceValues(values)
    guard let source else {
      return try Session.openBrowser(directory: directory.path, storage: nil)
    }
    guard let current else { throw CocoaError(.fileReadNoSuchFile) }
    let scoped = source.startAccessingSecurityScopedResource()
    defer { if scoped { source.stopAccessingSecurityScopedResource() } }
    let file = try FileHandle(forReadingFrom: source)
    defer { try? file.close() }
    var data = Data()
    defer { data.resetBytes(in: data.startIndex..<data.endIndex) }
    while data.count < 16384, let chunk = try file.read(upToCount: 16384 - data.count),
      !chunk.isEmpty
    {
      data.append(chunk)
    }
    guard !data.isEmpty, data.count < 16384 else { throw CocoaError(.fileReadCorruptFile) }
    return try current.pairProfile(data: data)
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
    Task {
      defer { busy = false }
      do {
        if let browser, !(await browser.readyToSwitch()) {
          error = "Finish downloads, save your edits and close recovery copies before connecting."
          return
        }
        let session = try await Task.detached(priority: .userInitiated) {
          try AppleProfile.open(source, current: current)
        }.value
        install(session)
      } catch {
        self.error =
          source == nil
          ? "Couldn’t open this browser profile." : "Couldn’t import the selected device profile."
      }
    }
  }

  func install(_ session: Session) {
    guard browser?.hasLocalEdits != true else {
      error = "Save your edits and restart to finish switching profiles."
      return
    }
    browser?.dispose()
    let next = Browsing(session: session)
    browser = next
    if let incoming {
      self.incoming = nil
      next.incoming(incoming)
    }
  }

  func preview(_ url: URL) {
    guard let link = webAddress(url: url.absoluteString) else { return }
    if let browser {
      (browser.access?.isolated ?? browser).incoming(link.url)
    } else {
      incoming = link.url
    }
  }
}

private struct LabWindow: View {
  @StateObject private var lab = Lab()
  @Environment(\.dismiss) private var dismiss
  var body: some View {
    VStack(spacing: 0) {
      Button("Return to browser") {
        lab.lock()
        dismiss()
      }.padding()
      RootView(lab: lab)
    }.preferredColorScheme(.light)
  }
}

struct AppleBrowser: View {
  @State private var profile = AppleProfile()
  @Environment(\.colorScheme) private var scheme
  @Environment(\.scenePhase) private var phase

  @MainActor private func followNetwork() async {
    let monitor = NWPathMonitor()
    let paths = AsyncStream<NWPath> { stream in
      monitor.pathUpdateHandler = { path in stream.yield(path) }
    }
    monitor.start(queue: .main)
    defer {
      monitor.pathUpdateHandler = nil
      monitor.cancel()
    }
    var previous: NWPath?
    for await path in paths {
      guard !Task.isCancelled else { break }
      defer { previous = path }
      // The first callback describes the current path. A transition from
      // unavailable back to the same interface still needs a fresh socket.
      if let previous, previous != path, path.status == .satisfied {
        profile.browser?.session.networkChanged()
      }
    }
  }

  private func keyboard(_ browser: Browsing) -> some View {
    Group {
      Button("Address") {
        browser.shortcut { $0.sheet = $0.addressPanel }
      }.keyboardShortcut("l")
      Button("Find on page") { browser.shortcut { $0.sheet = .find } }.keyboardShortcut("f")
      Button("Close tab") { browser.shortcut { $0.close($0.selected) } }.keyboardShortcut("w")
        .disabled(browser.selected.isEmpty)
      Button("Reopen closed tab") { browser.shortcut { $0.restore() } }
        .keyboardShortcut("t", modifiers: [.command, .shift])
      Button("Toggle sidebar") {
        browser.shortcut { model in
          if model.wide {
            model.settings { $0.compact.toggle() }
          } else {
            model.reveal.toggle()
          }
        }
      }.keyboardShortcut("b")
      Button("Reload") { browser.shortcut { $0.active?.driver?.reload() } }.keyboardShortcut("r")
      Group {
        Button("Previous Space") { browser.stepSpace(back: true) }
          .keyboardShortcut(.pageUp, modifiers: [.command, .shift])
        Button("Next Space") { browser.stepSpace() }
          .keyboardShortcut(.pageDown, modifiers: [.command, .shift])
      }.disabled(browser.visibleSpaces.count < 2)
    }.frame(width: 0, height: 0).clipped().opacity(0).accessibilityHidden(true)
      .disabled(!browser.acceptsShortcuts)
  }

  var body: some View {
    let current =
      profile.browser?.access?.child ?? profile.browser?.access?.isolated ?? profile.browser
    let look = Appearance(current?.prefs.appearance ?? "System", scheme)
    ZStack {
      look.wash.ignoresSafeArea()
      if let browser = profile.browser {
        if let access = browser.access, let prompt = access.prompt {
          PasswordView(access: access, request: prompt)
        } else if let child = browser.access?.child ?? browser.access?.isolated {
          if phase == .active, !child.side.locked {
            BrowserWindow(browser: child, pair: { _ in }, connected: { _ in }, lab: {})
              .id(ObjectIdentifier(child))
              .background { keyboard(child) }
              .trackInput(in: child)
          }
        } else if browser.side.locked {
          VStack(spacing: 20) {
            Image(systemName: "eye.slash").font(.largeTitle)
            Button("Resume browsing") { browser.resume() }.buttonStyle(.borderedProminent)
          }
        } else {
          BrowserWindow(
            browser: browser, pair: { profile.load($0) },
            connected: {
              if profile.browser === browser { profile.install($0) }
            }, lab: { profile.tests = true }
          )
          .id(ObjectIdentifier(browser))
          .background { keyboard(browser) }
        }
      } else if profile.error == nil && !profile.busy {
        Button("Try again") { profile.load() }
      }
      if profile.busy {
        look.wash.ignoresSafeArea()
        ProgressView()
      }
      if phase != .active {
        look.wash.ignoresSafeArea()
        Image(systemName: "eye.slash").font(.largeTitle)
      }
    }
    .tint(look.accent)
    .environment(\.look, look)
    .preferredColorScheme(look.scheme)
    .onOpenURL { profile.preview($0) }
    .onReceive(
      NotificationCenter.default.publisher(
        for: UIApplication.protectedDataWillBecomeUnavailableNotification)
    ) { _ in
      profile.browser?.access?.close()
    }
    .onReceive(
      NotificationCenter.default.publisher(for: UIApplication.willResignActiveNotification)
    ) { _ in
      profile.browser?.capture.leave()
      profile.browser?.access?.close()
    }
    .onDisappear {
      profile.browser?.capture.leave()
      profile.browser?.access?.close()
    }
    .onReceive(
      NotificationCenter.default.publisher(for: UIApplication.didReceiveMemoryWarningNotification)
    ) { _ in
      profile.browser?.trim(2)
      profile.browser?.access?.trim()
    }
    .onChange(of: phase) { _, state in
      guard let root = profile.browser else { return }
      let browser = root.access?.isolated ?? root
      if state != .active {
        browser.cancelRequests()
        root.access?.close()
        // Keep the initiating controls during an iOS permission alert.
        // Both views hide their contents while the scene is inactive.
        let keep = browser.sheet == .sync || (browser.sheet == .protections && !browser.separate)
        if state == .background || !keep { browser.sheet = nil }
        browser.reveal = false
        browser.offered = nil
        if state == .background { browser.closePreview() }
      } else {
        root.session.resumeSync()
        browser.refresh()
      }
      browser.present(state == .active)
    }
    .task { profile.load() }
    .task { await followNetwork() }
    .task(id: phase) {
      guard phase == .active else { return }
      while !Task.isCancelled {
        profile.browser?.access?.poll()
        profile.browser?.refresh()
        do { try await Task.sleep(for: .milliseconds(16)) } catch { break }
      }
    }
    .fullScreenCover(isPresented: $profile.tests) { LabWindow() }
    .alert(
      "Mellow Next",
      isPresented: Binding(get: { profile.error != nil }, set: { if !$0 { profile.error = nil } })
    ) {
      Button("OK") { profile.error = nil }
    } message: {
      Text(profile.error ?? "")
    }
  }
}
