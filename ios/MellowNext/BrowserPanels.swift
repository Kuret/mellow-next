import SwiftUI
import UniformTypeIdentifiers

private struct TimingCheck: View {
  let browser: Browsing

  var body: some View {
    TimelineView(.periodic(from: .now, by: 1)) { _ in
      Form {
        if let check = browser.session.sidebarCheck() {
          Section {
            if !check.result.isEmpty {
              Text(check.result).monospacedDigit()
            }
            Button(check.action) {
              browser.watchSidebar(!check.active)
              browser.sheet = nil
            }
            if check.hasReadings {
              Button("Copy timing report") {
                if let report = browser.session.sidebarReport() {
                  UIPasteboard.general.setItems(
                    [[UTType.plainText.identifier: report]], options: [.localOnly: true])
                  browser.sheet = nil
                }
              }
            }
          } footer: {
            Text(check.detail)
          }
        } else {
          Text("This check needs a live connection to a relay that supports it.")
        }
      }
    }.navigationTitle("Sidebar timing")
  }
}

extension Panel {
  fileprivate var name: String {
    switch self {
    case .newTab: "New tab"
    case .location: "Address"
    case .newFolder: "New folder"
    case .subfolder: "New subfolder"
    case .group: "New folder with selection"
    case .position(_, let inside): inside ? "Add to folder" : "Choose position"
    case .createSpace: "New Space"
    case .createIsolated: "New isolated Space"
    case .rename(let editor): editor.space ? "Rename Space" : "Rename"
    case .settings: "Settings"
    case .history: "History"
    case .find: "Find on page"
    case .keep: "Keep in a Space"
    case .sync: "Sync"
    case .protections: "Page protections"
    case .filters: "Lists and rules"
    case .copyLocal: "Copy local tabs"
    case .importZen: "Import from Zen"
    case .beforeImport: "Sidebar before import"
    case .move: "Move to"
    case .unfinished: "Unfinished moves"
    case .confirmMove(let request):
      if !request.available {
        "Move paused"
      } else {
        request.receipt == nil ? "Move only the address?" : "Finish this move?"
      }
    case .split: "Split with"
    case .close: "Unsaved changes"
    case .confirmClose(let request): request.title
    case .confirmLock: "Lock this Space?"
    }
  }
}

private struct Finder: View {
  let browser: Browsing
  let panel: Panel
  @State private var input = ""
  @State private var history = HistoryReader()
  @FocusState private var focus: Bool
  @Environment(\.look) private var look

  private var original: String? {
    if case .location(let tab) = panel { return tab }
    return nil
  }

  private var space: String? {
    if case .newTab(let space) = panel { return space }
    return nil
  }

  var commands: [Panel] {
    var values: [Panel] = [browser.newTabPanel, .newFolder, .history, .sync, .settings]
    if !browser.separate { values.insert(contentsOf: [.createSpace, .createIsolated], at: 2) }
    if let row = browser.row, !browser.side.essentials.contains(row) {
      if let source = browser.splitSource(row) { values.insert(.split(source), at: 1) }
      if browser.active != nil { values.insert(.find, at: 1) }
    }
    if browser.active != nil { values.append(.protections) }
    values.append(.filters)
    let query = input.dropFirst().trimmingCharacters(in: .whitespaces)
    return values.filter { query.isEmpty || $0.name.localizedCaseInsensitiveContains(query) }
  }

  private func submit() {
    if input.hasPrefix(">") {
      if let first = commands.first { browser.sheet = first }
    } else {
      browser.submit(input, in: original, space: space)
    }
  }

  private func result(title: String, hint: String, host: String, icon: SiteIcon? = nil) -> some View {
    HStack(spacing: 12) {
      SiteBadge(host: host, size: 25, icon: icon)
      VStack(alignment: .leading, spacing: 4) {
        Text(title).font(.body).foregroundStyle(look.ink).lineLimit(1)
        Text(hint).font(.caption).foregroundStyle(look.sub).lineLimit(1)
      }
    }
  }

  var body: some View {
    VStack(spacing: 6) {
      HStack(spacing: 10) {
        Image(systemName: "magnifyingglass").foregroundStyle(look.sub)
        TextField("Search or enter an address", text: $input)
          .textInputAutocapitalization(.never).autocorrectionDisabled().submitLabel(.go)
          .focused($focus).onSubmit(submit)
        if !input.isEmpty {
          SymbolButton("Clear", "xmark.circle.fill") {
            input = ""
            focus = true
          }
        }
      }.padding(.horizontal, 15).frame(minHeight: 52)
        .background(look.selected, in: RoundedRectangle(cornerRadius: 15)).padding(.horizontal, 14)
      List {
        if input.hasPrefix(">") {
          Section("Commands") {
            ForEach(commands) { entry in
              Button {
                input = ""
                browser.sheet = entry
              } label: {
                Label(entry.name, systemImage: "command")
              }
            }
          }
        } else {
          if let target = address(input: input, provider: browser.prefs.search) {
            Button(action: submit) {
              Label(
                target.search
                  ? "Search \(browser.prefs.search) for “\(input)”" : "Go to \(target.host)",
                systemImage: target.search ? "magnifyingglass" : "arrow.up.right"
              ).lineLimit(2)
            }
          }
          let matches = browser.session.findTabs(
            space: space ?? browser.side.spaceId, query: input, limit: 10)
          if !matches.isEmpty {
            Section("Switch to tab") {
              ForEach(matches, id: \.id) { tab in
                Button {
                  browser.choose(tab.spaceId)
                  browser.select(tab.id)
                } label: {
                  let icon = browser.side.item(tab.id).flatMap {
                    $0.url == tab.url ? browser.icons.lookup($0) : nil
                  }
                  result(
                    title: tab.title, hint: "\(tab.spaceName) · \(tab.host)", host: tab.host,
                    icon: icon)
                }
              }
            }
          }
          let visits = history.suggestions
          if !visits.isEmpty {
            Section("History") {
              ForEach(visits.prefix(6), id: \.url) { visit in
                Button {
                  browser.submit(visit.url, in: original, space: space)
                } label: {
                  result(title: visit.title, hint: visit.url, host: visit.host)
                }
              }
            }
          }
          Button {
            input = ">"
            focus = true
          } label: {
            Label("Commands", systemImage: "command")
          }
        }
      }.listStyle(.plain).scrollDismissesKeyboard(.immediately)
    }
    .onAppear {
      if let original {
        input = browser.pages[original]?.url ?? browser.side.item(original)?.url ?? ""
      }
      focus = true
    }
    // A change on another device can arrive while the Finder is open.
    .task(id: input) {
      while !Task.isCancelled && !input.hasPrefix(">") {
        history.suggest(input, limit: 6, in: browser)
        try? await Task.sleep(for: .seconds(1))
      }
    }
  }
}

private struct EditName: View {
  let browser: Browsing
  let panel: Panel
  @State private var name = ""
  @FocusState private var focus: Bool

  func submit() {
    let title = name.trimmingCharacters(in: .whitespacesAndNewlines)
    let space = browser.side.spaceId
    guard browser.sheet == panel, !title.isEmpty else { return }
    switch panel {
    case .createSpace: browser.newSpace(title)
    case .createIsolated: browser.access?.open(nil, title: title, from: browser)
    case .rename(let editor):
      browser.submitRename(editor, title: title)
      return
    case .newFolder: browser.edit(.newFolder, space, title)
    case .subfolder(let parent): browser.createFolder(title, under: parent)
    case .group(let pickup): browser.group(pickup, title: title)
    default: return
    }
    browser.sheet = nil
  }

  var body: some View {
    Form {
      if panel == .createIsolated {
        Text(
          "This Space has its own tabs, history, cookies and site data."
        )
      }
      TextField("Name", text: $name).focused($focus).onSubmit(submit)
      Button(panel == .createIsolated ? "Create without password" : "Save", action: submit)
        .disabled(
          name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
      if panel == .createIsolated {
        Button("Set password…", systemImage: "key") {
          do {
            let title = try browser.session.protectedTitle(title: name)
            browser.sheet = nil
            browser.access?.start(title: title)
          } catch {
            browser.message = error.localizedDescription
          }
        }
        Text("Hides the Space name and requires a password to unlock.").font(.footnote)
      }
    }
    .onAppear {
      if case .rename(let editor) = panel { name = editor.title }
      focus = true
    }
  }
}

private struct ProtectionsView: View {
  let browser: Browsing
  @Environment(\.scenePhase) private var phase

  var body: some View {
    Form {
      if let page = browser.active, let origin = page.activeOrigin {
        Section {
          Text(verbatim: origin).font(.body.weight(.medium))
            .fixedSize(horizontal: false, vertical: true)
            .environment(\.layoutDirection, .leftToRight)
          VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: WebKitRuntime.current)
            if !page.preview, let requested = WebKitRuntime.requested(browser.row) {
              Text(verbatim: requested).foregroundStyle(.secondary)
            }
          }.font(.subheadline)
          if !browser.protectedSpace && !page.preview {
            Button("Copy origin", systemImage: "doc.on.doc") {
              guard browser.active === page, page.activeOrigin == origin else { return }
              UIPasteboard.general.setItems(
                [[UTType.plainText.identifier: origin]], options: [.localOnly: true])
              browser.sheet = nil
            }
          }
        } header: {
          if origin.hasPrefix("https://") {
            Text("HTTPS")
          } else {
            Text("Unencrypted HTTP").foregroundStyle(.orange)
          }
        }
        PageFilterSection(browser: browser, page: page)
        if browser.showsPasswordTip(on: page) {
          Section("Password AutoFill") { PasswordSetupTip() }
        }
        Section {
          TabMediaControl(browser: browser, id: browser.selected)
          LabeledContent(
            "Site data",
            value: browser.dataStore == nil || page.preview
              ? "Temporary" : browser.separate ? "Isolated" : "Shared in ordinary Spaces")
        }
        if !browser.capture.busy, let site = CapturePage(page, in: browser) {
          CaptureSetup(browser: browser, site: site).id(site.document)
        }
      } else {
        Text("Open a page to see its protections.")
      }
    }
    .opacity(phase == .active ? 1 : 0)
    .accessibilityHidden(phase != .active)
  }
}

private struct PasswordSetupTip: View {
  var body: some View {
    Group {
      if #available(iOS 18, *) {
        Text("To use 1Password, go to Settings > General > AutoFill & Passwords, then turn on AutoFill for 1Password.")
      } else {
        Text("To use 1Password, go to Settings > Passwords > Password Options, then turn on AutoFill for 1Password.")
      }
    }
    .accessibilityIdentifier("passwords.setup")
  }
}

private struct PasswordTipsSection: View {
  let browser: Browsing
  @State private var failed = false

  var body: some View {
    let policy = browser.passwordPolicy
    Section {
      if let access = browser.linkAccess, policy.reason != .unavailable, policy.reason != .locked {
        Toggle(
          "Show AutoFill tips on this device",
          isOn: Binding(
            get: { MobilePasswords(session: browser.session).offersEnabled() },
            set: { on in
              failed = false
              Task {
                do { try await access.setPasswordTips(on) }
                catch { failed = true }
              }
            })
        )
        .disabled(access.savingPasswordTips)
        if failed { Text("Couldn’t save this setting.").foregroundStyle(.red) }
        if policy.allowsTips {
          PasswordSetupTip()
        } else if policy.reason != .device {
          Text("AutoFill tips are off for this Space.")
        }
      } else {
        Text("AutoFill tips are unavailable.")
      }
    } header: {
      Text("Password AutoFill")
    } footer: {
      Text(
        "Your device may still suggest passwords when AutoFill tips are off. Those suggestions aren’t limited to the accounts selected for this Space."
      )
      .accessibilityIdentifier("passwords.system")
    }
  }
}

private struct PreferencesView: View {
  let browser: Browsing
  let lab: () -> Void
  @State private var question = false
  @State private var clearSites = false
  @State private var changePersistence = false
  @State private var confirmHide = false
  @State private var chooseZen = false

  private func value<T>(_ key: WritableKeyPath<Preferences, T>) -> Binding<T> {
    Binding(
      get: { browser.prefs[keyPath: key] },
      set: { next in browser.settings { $0[keyPath: key] = next } })
  }

  var body: some View {
    Form {
      Section("Appearance") {
        Picker("Theme", selection: value(\.appearance)) {
          ForEach(Appearance.names, id: \.self) { Text($0) }
        }
        Toggle("Start page artwork", isOn: value(\.wallpaper))
        Toggle("Sidebar on the right", isOn: value(\.rightSide))
        Toggle("Collapse sidebar on wide screens", isOn: value(\.compact))
      }
      PasswordTipsSection(browser: browser)
      Section("Browsing") {
        Picker("Search engine", selection: value(\.search)) {
          ForEach(searchEngines(), id: \.self) { Text($0) }
        }
        EngineChoice(
          browser: browser, action: .globalEngine, target: "", value: browser.side.globalEngine)
        LabeledContent("On this device", value: WebKitRuntime.current)
        NavigationLink {
          FilterListsView(browser: browser)
        } label: {
          Label("Ad and tracker blocking", systemImage: "shield")
        }
        Toggle("Remember visits", isOn: value(\.rememberHistory))
        Text(
          browser.separate
            ? "Visits in this Space stay on this device."
            : (browser.side.paired
              ? "New visits recorded in ordinary Spaces on this device sync to your linked devices. Earlier visits stay on this device."
              : "Visits stay on this device.")
        ).font(.footnote).foregroundStyle(.secondary)
        if browser.protectedSpace {
          let saved = browser.dataStore != nil
          Toggle(
            "Keep site data after locking",
            isOn: Binding(
              get: { saved },
              set: { _ in changePersistence = true }
            )
          )
          .confirmationDialog(
            saved ? "Clear saved site data?" : "Keep site data after locking?",
            isPresented: $changePersistence, titleVisibility: .visible
          ) {
            Button(saved ? "Clear and turn off" : "Turn on", role: saved ? .destructive : nil) {
              browser.keepSitesAfterLock(!saved)
            }
            Button("Cancel", role: .cancel) {}
          } message: {
            Text(
              saved
                ? "This signs you out of sites in this Space. New site data will be temporary. Open pages will close. Unsaved edits and recovery copies will be lost."
                : "This Space will start with empty cookies and storage. Your device protects those files. The Space password does not encrypt them. Open pages will close. Unsaved edits and recovery copies will be lost."
            )
          }
        }
        if browser.dataStore != nil {
          Picker(
            "Clear site data automatically",
            selection: Binding(
              get: { browser.siteDays }, set: { browser.chooseSiteInterval($0) }
            )
          ) {
            Text("Off").tag(UInt16(0))
            Text("1 day").tag(UInt16(1))
            Text("7 days").tag(UInt16(7))
            Text("30 days").tag(UInt16(30))
          }
          .pickerStyle(.menu)
          Text(
            browser.separate
              ? "The next time you open this isolated Space after the interval, you’ll be signed out of its sites. Tabs and history stay. Open pages won’t be interrupted."
              : "The next time you open this profile after the interval, you’ll be signed out of sites in all ordinary Spaces on this device. Tabs and history stay. Open pages won’t be interrupted."
          ).font(.footnote).foregroundStyle(.secondary)
        }
        Button("Clear site data", role: .destructive) { clearSites = true }
          .confirmationDialog(
            "Clear site data?", isPresented: $clearSites, titleVisibility: .visible
          ) {
            Button("Clear site data", role: .destructive) { browser.resetSites() }
            Button("Cancel", role: .cancel) {}
          } message: {
            Text(
              browser.separate
                ? "This signs you out of sites in this Space on this device. Open pages will close. Unsaved edits and recovery copies will be lost. Tabs, history and downloaded files will stay."
                : "This signs you out of sites in all ordinary Spaces on this device. Open pages will close. Unsaved edits and recovery copies will be lost. Tabs, history and downloaded files will stay."
            )
          }
        Button("Clear history", role: .destructive) { question = true }
          .confirmationDialog("Clear history?", isPresented: $question, titleVisibility: .visible) {
            Button("Clear history", role: .destructive) { browser.clearHistory() }
            Button("Cancel", role: .cancel) {}
          } message: {
            Text(
              browser.separate
                ? "This clears visits, recently closed tabs, offline addresses and saved site icons in this Space on this device."
                : (browser.side.paired
                  ? "Synced visits clear on this device now and on other linked devices when they sync. Earlier visits stored only on other devices stay there. This also clears earlier visits, recently closed tabs, offline addresses and saved site icons on this device. Encrypted copies on the sync server and in backups may remain."
                  : "This clears visits, recently closed tabs, offline addresses and saved site icons on this device.")
            )
          }
      }
      Section {
        Button("Sync") { browser.sheet = .sync }
        if !browser.separate {
          Button("Hide session") { confirmHide = true }
            .confirmationDialog(
              "Hide this session?", isPresented: $confirmHide, titleVisibility: .visible
            ) {
              Button("Hide session", role: .destructive) { browser.hide(confirmed: true) }
              Button("Cancel", role: .cancel) {}
            } message: {
              Text(
                "This closes open pages and discards unsaved edits, including those in isolated Spaces. Your tabs stay in the sidebar. Anyone who can use this device can show the session again."
              )
            }
        }
      }
      Section("Spaces") { AccessControls(browser: browser) }
      Section("Import") {
        if !browser.protectedSpace { Button("Import from Zen…") { chooseZen = true } }
        Button("Sidebar before import") { browser.showBeforeImport() }
      }
      Section("Experimental build") {
        let version = buildLabel()
        Button {
          UIPasteboard.general.setItems(
            [[UTType.plainText.identifier: "Mellow Next \(version)"]], options: [.localOnly: true])
          browser.sheet = nil
        } label: {
          LabeledContent("Version \(version)", value: "Copy")
        }
        Text("Use test pages and synthetic data. Avoid personal accounts.")
        if !browser.separate {
          Button("Open engine tests") {
            browser.sheet = nil
            lab()
          }
        }
      }
    }
    .fileImporter(
      isPresented: $chooseZen, allowedContentTypes: [.data], allowsMultipleSelection: true
    ) { result in
      guard browser.sheet == .settings, !browser.side.locked, !browser.protectedSpace else { return }
      switch result {
      case .success(let files): browser.reviewZen(files)
      case .failure:
        browser.sheet = nil
        browser.message = "Couldn’t open the selected files."
      }
    }
  }
}

private struct KeepDestinationList: View {
  let offer: IncomingLink

  var body: some View {
    List {
      Section {
        Text(verbatim: offer.link.url).textSelection(.enabled)
      } footer: {
        Text("Keep opens a new tab. Preview sign-ins stay separate.")
      }
      if offer.failed { Text("Couldn’t open this Space.").foregroundStyle(.secondary) }
      if offer.busy {
        ProgressView()
      } else if let place = offer.chosen {
        if let side = place.sidebar {
          Section(place.name) {
            Button("Keep in this Space", systemImage: "arrow.up.right") {
              offer.keep(place, folder: "")
            }
            ForEach(side.rows.filter { $0.folder }, id: \.id) { folder in
              Button(folder.title, systemImage: "folder") {
                offer.keep(place, folder: folder.id)
              }
              .padding(.leading, CGFloat(min(5, folder.depth)) * 13)
            }
          }
        }
        if offer.directory != nil {
          Button("All Spaces", systemImage: "chevron.left") { offer.reset() }
        }
      } else if let main = offer.directory {
        ForEach(main.sidebar().spaces, id: \.id) { space in
          Button(space.name, systemImage: "square.stack.3d.up") { offer.ordinary(space.id) }
        }
        let isolated = main.isolatedSpaces()
        if !isolated.isEmpty {
          Section("Isolated") {
            ForEach(isolated, id: \.id) { entry in
              Button(entry.label, systemImage: "shippingbox") {
                Task { await offer.isolated(entry.id) }
              }
            }
          }
        }
        let protected = main.protectedSpaces()
        if !protected.isEmpty {
          Section("Unlock to choose a Space or folder") {
            ForEach(protected, id: \.id) { entry in
              Button(entry.label, systemImage: "lock") { offer.unlock(entry.id) }
            }
          }
        }
      }
    }
  }
}

private struct EditReviewLink: View {
  let browser: Browsing
  @State private var selected: EditReview?

  var body: some View {
    if !browser.side.locked && browser.side.conflicts > 0 {
      let space = browser.side.spaceId
      let entries = browser.session.editReviews(space: space)
      if !entries.isEmpty {
        NavigationLink {
          List {
            Section {
              ForEach(entries, id: \.token) { entry in
                Button {
                  selected = entry
                } label: {
                  VStack(alignment: .leading, spacing: 5) {
                    Text(entry.current).lineLimit(1)
                    Text(entry.mine).font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
                  }
                }
              }
            } footer: {
              Text("Choose an item to compare the current version with your change.")
            }
          }
          .navigationTitle("Review conflicts")
          .navigationDestination(item: $selected) { choice in
            if !browser.side.locked && choice.space == browser.side.spaceId {
              Form {
                Section("Current") { Text(verbatim: choice.current) }
                Section("My change") { Text(verbatim: choice.mine) }
                if let reason = choice.blocked {
                  Text(reason).foregroundStyle(.secondary)
                }
                Button("Keep current") { browser.resolveEdit(choice, useMine: false) }
                if choice.blocked == nil {
                  Button("Use my change") { browser.resolveEdit(choice, useMine: true) }
                }
                Button("Cancel", role: .cancel) { selected = nil }
              }
              .navigationTitle(choice.kind)
            }
          }
        } label: {
          Label("Review conflicts (\(entries.count))", systemImage: "pencil")
        }
      }
    }
  }
}

private struct HistoryList: View {
  let browser: Browsing
  @State private var query = ""
  @State private var reader = HistoryReader()
  @Environment(\.look) private var look

  private struct Day: Identifiable {
    let id: String
    let name: String?
    var visits: [HistoryVisit]
  }

  // Visits arrive newest first. An isolated Space keeps no visit times. An
  // ordinary profile has none for visits from before they synced, which
  // come last.
  private var days: [Day] {
    let calendar = Calendar.current
    var result = [Day]()
    var current: Date?
    for visit in reader.visits {
      let start =
        visit.visitedMs > 0
        ? calendar.startOfDay(for: Date(timeIntervalSince1970: Double(visit.visitedMs) / 1000))
        : Date.distantPast
      if start == current, !result.isEmpty {
        result[result.count - 1].visits.append(visit)
        continue
      }
      current = start
      let name: String? =
        if visit.visitedMs <= 0 {
          browser.separate ? nil : "Earlier on this device"
        } else if calendar.isDateInToday(start) {
          "Today"
        } else if calendar.isDateInYesterday(start) {
          "Yesterday"
        } else {
          start.formatted(date: .complete, time: .omitted)
        }
      result.append(Day(id: visit.id, name: name, visits: [visit]))
    }
    return result
  }

  private func savedButtons(_ tabs: [SavedTab]) -> some View {
    ForEach(tabs, id: \.token) { tab in
      Button {
        browser.restore(token: tab.token)
      } label: {
        VStack(alignment: .leading, spacing: 5) {
          Text(tab.title).font(.body).lineLimit(1)
          Text(tab.url).font(.caption).foregroundStyle(look.sub).lineLimit(2)
        }
      }
    }
  }

  private func row(_ visit: HistoryVisit) -> some View {
    Button {
      browser.submit(visit.url)
    } label: {
      HStack(alignment: .firstTextBaseline, spacing: 10) {
        VStack(alignment: .leading, spacing: 5) {
          Text(visit.title).font(.body).lineLimit(1)
          Text(visit.url).font(.caption).foregroundStyle(look.sub).lineLimit(1)
        }
        if visit.visitedMs > 0 {
          Spacer(minLength: 0)
          Text(
            Date(timeIntervalSince1970: Double(visit.visitedMs) / 1000)
              .formatted(date: .omitted, time: .shortened)
          ).font(.caption).monospacedDigit().foregroundStyle(look.sub)
        }
      }
    }
  }

  var body: some View {
    let searching = !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    let saved = searching ? [] : browser.session.savedTabs(space: browser.side.spaceId)
    let offline = saved.filter { $0.offline }
    let closed = saved.filter { !$0.offline }
    List {
      if !searching { EditReviewLink(browser: browser) }
      if !offline.isEmpty {
        Section {
          savedButtons(offline)
        } header: {
          Text("Offline addresses")
        } footer: {
          Text("Another device changed the same tab. Choose an address to open it in a new tab.")
        }
      }
      if !closed.isEmpty {
        NavigationLink {
          List { savedButtons(closed) }.navigationTitle("Recently closed")
        } label: {
          Label("Recently closed", systemImage: "arrow.uturn.backward")
        }
      }
      ForEach(days) { day in
        Section {
          ForEach(day.visits, id: \.id) { row($0) }
        } header: {
          if let name = day.name { Text(name) }
        }
      }
      if reader.loading {
        ProgressView().frame(maxWidth: .infinity)
      } else if reader.more {
        // Scrolling here loads the next page. The button does the same from a keyboard.
        Button("Show older visits", systemImage: "clock.arrow.circlepath") {
          reader.older(in: browser)
        }
        .onAppear { reader.older(in: browser) }
      } else if reader.visits.isEmpty {
        Text(searching ? "No visits match your search." : "No visits yet.")
          .foregroundStyle(.secondary)
      }
    }
    .searchable(text: $query, prompt: "Search history")
    .autocorrectionDisabled().textInputAutocapitalization(.never)
    // Clearing history or a visit on another device changes the list while it is open.
    .task(id: query) {
      while !Task.isCancelled {
        reader.show(query, in: browser)
        try? await Task.sleep(for: .seconds(1))
      }
    }
  }
}

struct BrowserPanels: View {
  let browser: Browsing
  let panel: Panel
  let pair: (URL) -> Void
  let connected: (Session) -> Void
  let lab: () -> Void
  @State private var find = ""
  @State private var stacked = false
  @State private var importing = false
  @State private var confirmProfile = false
  @State private var switching = false
  @State private var chosen = ""
  @Environment(\.look) private var look

  private func changeProfile() {
    guard !switching else { return }
    switching = true
    Task {
      defer { switching = false }
      await browser.changeProfile { connected($0) }
    }
  }

  private var sync: some View {
    let linked = browser.side.paired
    let canSwitch = !browser.separate && browser.session.canSwitchProfile()
    return Form {
      Section {
        LabeledContent("Status", value: browser.side.status)
        LabeledContent("Pending", value: String(browser.side.pending))
        LabeledContent("Past conflicts", value: String(browser.side.conflicts))
        EditReviewLink(browser: browser)
        if linked {
          TimelineView(.periodic(from: .now, by: 1)) { _ in
            Text(browser.session.syncDetails())
              .font(.subheadline)
              .foregroundStyle(.secondary)
          }
        }
        if linked && !browser.separate {
          TimelineView(.periodic(from: .now, by: 1)) { _ in
            if browser.session.sidebarCheck() != nil {
              NavigationLink("Check sync timing") {
                TimingCheck(browser: browser)
              }
            }
          }
        }
        if browser.side.conflicts > 0
          && browser.session.savedTabs(space: browser.side.spaceId).contains(where: { $0.offline })
        {
          Button("Review offline addresses") { browser.sheet = .history }
        }
        if browser.protectedSpace {
          Text("Lock this Space to manage sync.")
        } else if browser.isolatedID != nil {
          AccessControls(browser: browser)
        } else if browser.side.paired {
          Button(browser.offline ? "Reconnect" : "Work offline") {
            browser.offline.toggle()
            browser.session.setOnline(online: !browser.offline)
          }
        } else if !canSwitch {
          Button("Import device profile") { importing = true }
            .disabled(browser.hasLocalEdits)
        }
        if canSwitch {
          if linked && browser.session.canCopyLocalTabs() {
            Button("Copy local tabs") { browser.listLocalTabs() }
          }
          if browser.hasLocalEdits {
            Text(
              "Finish downloads, save your edits and close recovery copies in every Space first.")
          } else {
            Button(linked ? "Switch to local tabs" : "Switch to synced tabs") {
              confirmProfile = true
            }
          }
        }
        if !browser.separate, let page = try? browser.session.deviceLink(),
          page.step != .unavailable
        {
          if !browser.side.paired && browser.hasLocalEdits {
            Text("Save your edits and close recovery copies before linking this device.")
          } else {
            let recovery = page.step == .beforeBackup || page.step == .backupCode
            let changing = page.step == .serverEntry || page.step == .serverReview
            if !recovery && !changing {
              NavigationLink(browser.side.paired ? "Add a device" : "Link this device") {
                DeviceSetupView(browser: browser, connected: connected)
              }
            }
            if changing || page.canChangeServer {
              NavigationLink("Update server key") {
                DeviceSetupView(browser: browser, changeServer: true, connected: connected)
              }
            }
            if recovery || page.step == .linked {
              NavigationLink("Recovery code") {
                DeviceSetupView(browser: browser, backup: true, connected: connected)
              }
            }
            if linked {
              NavigationLink("Linked devices") {
                LinkedDevicesView(session: browser.session)
              }
            }
          }
        }
      } footer: {
        Text(
          !linked
            ? "Tabs, visits and sign-ins stay on this device."
            : (browser.separate
              ? "Tab addresses, names and layout sync. Visits and sign-ins stay on this device."
              : "Tab addresses, names and layout sync. New visits in ordinary Spaces also sync. Earlier visits and sign-ins stay on this device.")
        )
      }
    }
    .disabled(switching).interactiveDismissDisabled(switching)
    .overlay { if switching { ProgressView() } }
    .confirmationDialog(
      linked ? "Switch to local tabs?" : "Switch to synced tabs?",
      isPresented: $confirmProfile, titleVisibility: .visible
    ) {
      Button(linked ? "Use local tabs" : "Use synced tabs") { changeProfile() }
      Button("Cancel", role: .cancel) {}
    } message: {
      Text(
        linked
          ? "This closes open pages and pauses sync. Pending changes will sync when you switch back. Local tabs stay on this device."
          : "This closes open pages and resumes sync. Your local tabs stay in their own profile.")
    }
    .fileImporter(isPresented: $importing, allowedContentTypes: [.json, .data]) { result in
      if let url = try? result.get() { pair(url) }
    }
  }

  @ViewBuilder private func destinations(_ pickup: TabPickup) -> some View {
    List {
      if !chosen.isEmpty, let space = browser.side.spaces.first(where: { $0.id == chosen }) {
        Section(space.name) {
          Button("Move to this Space", systemImage: "arrow.up.right") {
            browser.move(pickup, .space, space.id)
          }
          let exclude = pickup.excludes(in: browser.side)
          let available = browser.session.workspace(space: space.id).rows.filter {
            $0.folder && !exclude.contains($0.id)
          }
          ForEach(available, id: \.id) { folder in
            Button(folder.title, systemImage: "folder") {
              browser.move(pickup, to: folder, in: space.id)
            }
            .padding(.leading, CGFloat(min(5, folder.depth)) * 13)
          }
        }
        Button("All Spaces", systemImage: "chevron.left") { chosen = "" }
      } else {
        if browser.side.item(pickup.source) != nil {
          NavigationLink {
            TabPositionView(browser: browser, pickup: pickup)
          } label: {
            Label("Choose position…", systemImage: "arrow.up.arrow.down")
          }
        }
        ForEach(browser.side.spaces, id: \.id) { space in
          Button(space.name, systemImage: "square.stack.3d.up") { chosen = space.id }
        }
        if browser.side.item(pickup.source)?.folder == false {
          let targets = browser.session.addressTargets()
          if !targets.isEmpty {
            Section("Move only the address") {
              ForEach(targets, id: \.id) { target in
                Button(target.label, systemImage: target.symbol) {
                  browser.reviewAddress(pickup.source, to: target.id)
                }
              }
            }
          }
        }
      }
    }
  }

  private func review(_ request: AddressMove) -> some View {
    let destination =
      switch request.target.kind {
      case .ordinary: "the ordinary Space “\(request.target.label)”"
      case .isolated: "the isolated Space “\(request.target.label)”"
      case .protected: request.target.label
      }
    return Form {
      Section {
        if request.available {
          Text(
            "A new tab in \(destination) will save the full address, including any query or fragment."
          )
          if browser.protectedSpace && request.target.kind != .protected {
            Text("Anyone with access to that Space can read the address without this Space’s password.")
          }
          Text(
            "Sign-ins, page history and unsaved edits stay in this Space. The original tab closes after the new tab is saved."
          )
        } else {
          Text("Unlock the destination Space first. Then review the move to \(destination) again.")
        }
        Text(verbatim: request.url).textSelection(.enabled)
      }
      Button("Cancel", role: .cancel) { browser.sheet = nil }
      if request.available {
        Button(request.receipt == nil ? "Move address" : "Finish move", systemImage: "arrow.right") {
          browser.confirmAddress(request)
        }
      }
      if request.receipt != nil {
        Section {
          Button("Stop move") { browser.stopMove(request) }
        } footer: {
          Text("Stopping keeps the original tab and any copy already saved.")
        }
      }
    }
  }

  private func split(_ source: SplitSource) -> some View {
    let other = browser.side.rows.filter { !$0.folder && !$0.split && $0.id != source.tab.id }
    return List {
      Picker("Layout", selection: $stacked) {
        Text("Side by side").tag(false)
        Text("Stacked").tag(true)
      }.pickerStyle(.segmented)
      if other.isEmpty { Text("Open another tab in this Space to create a split.") }
      ForEach(other, id: \.id) { tab in
        Button(tab.title, systemImage: "rectangle.split.2x1") {
          browser.split(source, with: tab.pick, stacked: stacked)
        }
      }
    }
  }

  @ViewBuilder private var bodyPanel: some View {
    switch panel {
    case .newTab, .location: Finder(browser: browser, panel: panel)
    case .newFolder, .subfolder, .group, .createSpace, .createIsolated, .rename:
      EditName(browser: browser, panel: panel)
    case .settings: PreferencesView(browser: browser, lab: lab)
    case .sync: sync
    case .protections: ProtectionsView(browser: browser)
    case .filters: FilterListsView(browser: browser)
    case .copyLocal: LocalCopyPanel(browser: browser)
    case .importZen, .beforeImport: ZenPanel(browser: browser)
    case .move(let pickup): destinations(pickup)
    case .position(let pickup, let inside):
      TabPositionView(browser: browser, pickup: pickup, inside: inside)
    case .confirmMove(let request): review(request)
    case .unfinished:
      List(browser.pendingMoves, id: \.tab) { request in
        Button {
          browser.reviewAddress(request.tab, to: request.target.id)
        } label: {
          LabeledContent(request.target.label, value: webAddress(url: request.url)?.host ?? "")
        }
      }
    case .keep:
      if let offer = browser.offered { KeepDestinationList(offer: offer) }
    case .split(let source): split(source)
    case .find:
      Form {
        TextField("Find on page", text: $find).onSubmit {
          browser.active?.driver?.find(find, reverse: false)
        }
        Button("Next") { browser.active?.driver?.find(find, reverse: false) }
        Button("Previous") { browser.active?.driver?.find(find, reverse: true) }
      }
    case .confirmClose(let request):
      Form {
        Text(request.detail)
        Button("Cancel", role: .cancel) { browser.sheet = nil }
        Button("Close tabs", role: .destructive) { browser.closeSelection(request) }
      }
    case .close(let id):
      Form {
        Text(
          browser.pages[id]?.addressUnsaved == true
            ? "Closing this tab will discard the unsaved address and any edits on this page."
            : "Closing this tab discards unsaved edits on this device."
        )
        Button("Close tab", role: .destructive) {
          browser.sheet = nil
          browser.close(id, confirmed: true)
        }
      }
    case .confirmLock:
      Form {
        Text(
          browser.protectedSpace
            ? "Locking closes all pages in this Space and discards unsaved edits. You’ll need the password to unlock it."
            : "Locking closes all pages in this Space and discards unsaved edits. You can reopen it without a password."
        )
        Button("Lock Space", role: .destructive) { browser.confirmLock() }
      }
    case .history: HistoryList(browser: browser)
    }
  }

  var body: some View {
    NavigationStack {
      bodyPanel.navigationTitle(panel.name).navigationBarTitleDisplayMode(.inline)
        .toolbar {
          ToolbarItem(placement: .cancellationAction) {
            Button(
              panel == .keep || panel == .copyLocal || panel == .confirmLock ? "Cancel" : "Done"
            ) {
              browser.sheet = nil
            }
          }
        }
        .scrollContentBackground(.hidden).background(look.wash)
    }.presentationDetents([.medium, .large]).presentationDragIndicator(.visible)
  }
}
