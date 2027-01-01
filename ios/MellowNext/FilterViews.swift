import SwiftUI

/// Blocking on the page in front, from the shield.
struct PageFilterSection: View {
  let browser: Browsing
  let page: BrowserPage
  @State private var onlyHost: Bool?

  var body: some View {
    let filters = browser.filters
    if let current = filters.page(page.space, url: page.url) {
      let exact = current.host != nil && (onlyHost ?? (current.hostOn != nil))
      let name = exact ? current.host ?? current.site : current.site
      Section {
        Toggle(
          isOn: Binding(
            get: { current.on }, set: { browser.block($0, on: page, exact: exact) })
        ) {
          Text("Blocking \(current.on ? "on" : "off") for \(name)")
        }
        if let host = current.host {
          Picker("Applies to", selection: Binding(get: { exact }, set: { onlyHost = $0 })) {
            Text(verbatim: current.site).tag(false)
            Text("Only for \(host)").tag(true)
          }
        }
        if current.on {
          Button("Site not working?", systemImage: "wrench.and.screwdriver") {
            page.unblocked = true
            browser.block(false, on: page, exact: exact)
          }
        } else if page.unblocked {
          Button("Turn back on", systemImage: "shield") {
            page.unblocked = false
            browser.block(true, on: page, exact: exact)
          }
        }
        NavigationLink("Lists and rules") { FilterListsView(browser: browser) }
      } header: {
        Text("Ad and tracker blocking")
      } footer: {
        Text(filterCapabilities(engine: .webKit).limits)
      }
    }
  }
}

/// The Space's own choice. It wins over the switch for every Space.
struct SpaceFilterChoice: View {
  let browser: Browsing

  var body: some View {
    let space = browser.side.spaceId
    if let settings = browser.filters.settings(space) {
      Picker(
        "Blocking in this Space", systemImage: "shield",
        selection: Binding(
          get: { settings.spaceEnabled },
          set: { on in
            browser.changeFilters(reload: browser.active) {
              try $0.setSpaceFiltering(space: space, on: on)
            }
          })
      ) {
        Text("Follow (\(settings.enabled ? "on" : "off"))").tag(Bool?.none)
        Text("On").tag(Bool?.some(true))
        Text("Off").tag(Bool?.some(false))
      }.pickerStyle(.menu)
    }
  }
}

private struct FilterGroup: Identifiable {
  let id: String
  var title: String {
    switch id {
    case "BuiltIn": "Built-in"
    case "Cookies": "Cookie notices"
    case "Custom": "Your lists"
    default: id
    }
  }
  var lists: [FilterList]

  static func all(_ lists: [FilterList]) -> [FilterGroup] {
    var groups = [FilterGroup]()
    for list in lists {
      if let at = groups.firstIndex(where: { $0.id == list.group }) {
        groups[at].lists.append(list)
      } else {
        groups.append(FilterGroup(id: list.group, lists: [list]))
      }
    }
    return groups
  }
}

private struct FilterListRow: View {
  let browser: Browsing
  let list: FilterList

  private var detail: String {
    if let error = list.error {
      return list.errorLine.map { "\(error) Line \($0.formatted())." } ?? error
    }
    if list.updating { return "Updating…" }
    let when =
      if let updated = list.updated {
        "Updated "
          + Date(timeIntervalSince1970: Double(updated)).formatted(.relative(presentation: .named))
      } else {
        list.rules > 0 ? "Came with Mellow Next" : "Not downloaded yet"
      }
    return list.rules > 0 ? "\(list.rules.formatted()) rules · \(when)" : when
  }

  var body: some View {
    Toggle(
      isOn: Binding(
        get: { list.on },
        set: { on in
          let id = list.id
          browser.changeFilters { try $0.setFilterList(id: id, on: on) }
        })
    ) {
      VStack(alignment: .leading, spacing: 3) {
        Text(verbatim: list.name)
        Text(detail).font(.caption).foregroundStyle(list.error == nil ? Color.secondary : .orange)
        if list.trusted && list.group == "Custom" {
          Text("Trusted").font(.caption).foregroundStyle(.secondary)
        }
      }
    }
    .swipeActions {
      if list.group == "Custom" {
        Button("Remove", role: .destructive) {
          let id = list.id
          browser.changeFilters { try $0.removeFilterList(id: id) }
        }
      }
    }
  }
}

struct FilterListsView: View {
  let browser: Browsing

  var body: some View {
    let space = browser.side.spaceId
    // Downloads finish without a change in the settings.
    TimelineView(.periodic(from: .now, by: 1)) { _ in
      Form {
        if let settings = browser.filters.settings(space) {
          if browser.separate {
            own(settings)
          } else {
            ordinary(settings, space: space)
          }
        } else {
          Text("Couldn’t read the blocking settings. Pages use the last rules that worked.")
        }
      }
    }
    .navigationTitle("Lists and rules")
    .task(id: space) { _ = await browser.filters.prepare(space) }
  }

  @ViewBuilder private func ordinary(_ settings: FilterSettings, space: String) -> some View {
    Section {
      Toggle(
        "Block ads and trackers",
        isOn: Binding(
          get: { settings.enabled },
          set: { on in
            browser.changeFilters(reload: browser.active) { try $0.setFiltering(on: on) }
          }))
      SpaceFilterChoice(browser: browser)
      NavigationLink("My rules") { FilterRulesView(browser: browser, space: space) }
      NavigationLink("Sites where blocking is off") {
        FilterSitesView(browser: browser, space: space)
      }
    } footer: {
      Text("Changes apply to pages you open from now on.")
    }
    Section {
      Button("Update now", systemImage: "arrow.clockwise") { browser.filters.updateNow() }
        .disabled(settings.lists.contains { $0.updating })
      NavigationLink("Add a list…") { AddFilterList(browser: browser) }
    }
    ForEach(FilterGroup.all(settings.lists)) { group in
      let on = group.lists.filter(\.on).count
      Section {
        DisclosureGroup("\(group.title) · \(on) of \(group.lists.count) on") {
          ForEach(group.lists, id: \.id) { FilterListRow(browser: browser, list: $0) }
        }
      } footer: {
        if group.id == "Cookies" {
          Text(
            "These lists hide cookie notices. They don’t answer them, and a few sites stop working without an answer."
          )
        }
      }
    }
  }

  @ViewBuilder private func own(_ settings: FilterSettings) -> some View {
    let space = browser.side.spaceId
    Section {
      SpaceFilterChoice(browser: browser)
    } footer: {
      Text(
        "This Space uses the lists and rules of your ordinary Spaces. What you add here stays in this Space."
      )
    }
    Section {
      NavigationLink("My rules in this Space") { FilterRulesView(browser: browser, space: space) }
      NavigationLink("Sites where blocking is off") {
        FilterSitesView(browser: browser, space: space)
      }
    } header: {
      Text("Only in this Space")
    } footer: {
      Text(
        "In WebKit, a rule in this Space can’t allow something that a list blocks. To open a site without blocking, turn blocking off for that site."
      )
    }
  }
}

private struct FilterSitesView: View {
  let browser: Browsing
  let space: String

  var body: some View {
    let sites = (browser.filters.settings(space)?.sites ?? []).filter { !$0.on }
    List {
      if sites.isEmpty {
        Text("Blocking is on for every site. If a site doesn’t work, open the shield on its page.")
          .foregroundStyle(.secondary)
      }
      ForEach(sites, id: \.self) { site in
        let inherited = browser.separate && !site.own
        HStack {
          VStack(alignment: .leading, spacing: 3) {
            Text(verbatim: site.host)
            Text(
              inherited
                ? "From your ordinary Spaces" : site.exact ? "Only this host" : "And its subdomains"
            ).font(.caption).foregroundStyle(.secondary)
          }
          Spacer()
          Button("Turn on") {
            let space = self.space
            browser.changeFilters(reload: browser.active) {
              // An inherited entry stays. This Space gets its own choice.
              try $0.setSiteFiltering(
                space: space, url: "https://\(site.host)/", exact: site.exact,
                on: inherited ? true : nil)
            }
          }.buttonStyle(.borderless)
        }
      }
    }.navigationTitle("Sites where blocking is off")
  }
}

private struct FilterRulesView: View {
  let browser: Browsing
  let space: String
  @State private var opened: String?
  @State private var text = ""
  @State private var errors: [RuleError] = []
  @State private var saved = false
  @State private var saving = false
  @FocusState private var focus: Bool

  private func save() {
    guard let opened, !saving else { return }
    let (space, text) = (self.space, self.text)
    saving = true
    browser.write(onFinish: { saving = false }) {
      try $0.saveEditedRules(space: space, opened: opened, text: text)
    } after: { found in
      errors = found
      saved = true
      focus = false
      Task {
        _ = await browser.filters.prepare(space)
        browser.filters.changed()
        // Lines with an error stay in the editor, so they can be corrected.
        self.opened = browser.filters.settings(space)?.rules ?? text
      }
    }
  }

  var body: some View {
    Form {
      Section {
        TextEditor(text: $text)
          .font(.footnote.monospaced()).frame(minHeight: 180)
          .textInputAutocapitalization(.never).autocorrectionDisabled()
          .focused($focus)
          .accessibilityLabel("My rules, one per line")
          .onChange(of: text) { saved = false }
        Button(saving ? "Saving…" : "Save") { save() }
          .disabled(saving || opened == nil || text == opened)
      } footer: {
        Text("One rule per line, in the same format as uBlock Origin.")
      }
      if !errors.isEmpty {
        Section("Lines that weren’t saved") {
          ForEach(errors, id: \.line) { error in
            Text("Line \(error.line): \(error.reason)").font(.footnote)
          }
        }
      } else if saved {
        Text("Rules saved. They apply to pages you open from now on.")
      }
      Section {
        Toggle(
          "Allow trusted rules",
          isOn: Binding(
            get: { browser.filters.settings(space)?.rulesTrusted == true },
            set: { on in
              let space = self.space
              browser.changeFilters { try $0.setRulesTrusted(space: space, on: on) }
            }))
      } footer: {
        Text("Trusted rules can change cookies and stored data on the sites you visit.")
      }
    }
    .navigationTitle(browser.separate ? "My rules in this Space" : "My rules")
    .onAppear {
      guard opened == nil, let rules = browser.filters.settings(space)?.rules else { return }
      opened = rules
      text = rules
    }
    .interactiveDismissDisabled(opened != nil && text != opened && !saved)
  }
}

private struct AddFilterList: View {
  let browser: Browsing
  @State private var address = ""
  @State private var found: FilterPreview?
  @State private var trusted = false
  @State private var checking = false
  @State private var problem: String?
  @Environment(\.dismiss) private var dismiss

  private func check() {
    let url = address.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !url.isEmpty, !checking else { return }
    checking = true
    problem = nil
    found = nil
    let filters = browser.filters
    let trust = trusted
    Task {
      defer { checking = false }
      guard let core = await filters.open() else {
        problem = "Couldn’t open the filter lists."
        return
      }
      let result = await Task.detached(priority: .userInitiated) {
        Result { try core.preview(url: url, trusted: trust) }
      }.value
      guard url == address.trimmingCharacters(in: .whitespacesAndNewlines) else { return }
      switch result {
      case .success(let preview): found = preview
      case .failure(let error as LabError): problem = error.userMessage
      case .failure: problem = "Couldn’t check this list."
      }
    }
  }

  private func count(_ label: String, _ value: UInt32) -> some View {
    LabeledContent(label, value: value.formatted())
  }

  var body: some View {
    Form {
      Section {
        TextField("https://", text: $address)
          .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
          .onSubmit(check)
          .onChange(of: address) { found = nil }
        Button(checking ? "Checking the list…" : "Check list", action: check)
          .disabled(checking || address.isEmpty)
      } header: {
        Text("Address")
      } footer: {
        if let problem { Text(problem).foregroundStyle(.orange) }
      }
      if let found {
        Section(found.title) {
          LabeledContent("Size", value: Int64(found.bytes).formatted(.byteCount(style: .file)))
          count("Network rules", found.network)
          count("Cosmetic rules", found.cosmetic)
          count("Scriptlet rules", found.scriptlets)
          if found.needsTrust > 0 { count("Rules that need a trusted list", found.needsTrust) }
          if found.unsupported > 0 { count("Unsupported rules", found.unsupported) }
          DisclosureGroup("First rules in this list") {
            ForEach(Array(found.sample.enumerated()), id: \.offset) { _, rule in
              Text(verbatim: rule).font(.caption.monospaced()).lineLimit(2)
            }
          }
        }
        Section {
          Picker("Trust", selection: $trusted) {
            Text("Standard").tag(false)
            Text("Trusted").tag(true)
          }.pickerStyle(.segmented)
          Button("Add list") {
            let (url, title, trust) = (found.url, found.title, trusted)
            browser.changeFilters { try $0.addFilterList(url: url, title: title, trusted: trust) }
            dismiss()
          }
        } footer: {
          Text("A trusted list can change cookies and stored data on the sites you visit.")
        }
      }
    }.navigationTitle("Add a list")
  }
}

/// A list names this page as malicious. Nothing of it was opened.
struct StoppedPage: View {
  let page: BrowserPage
  let address: String
  let close: () -> Void
  @State private var confirm = false

  var body: some View {
    let host = webAddress(url: address)?.host ?? ""
    ContentUnavailableView {
      Label("Dangerous page stopped", systemImage: "exclamationmark.shield")
    } description: {
      Text("A list marks \(host) as dangerous. Mellow Next didn’t open it.")
      Text(verbatim: address).lineLimit(4).textSelection(.enabled)
    } actions: {
      Button("Go back", action: close).buttonStyle(.borderedProminent)
      Button("Open anyway") { confirm = true }.buttonStyle(.bordered)
        .confirmationDialog(
          "Open this page anyway?", isPresented: $confirm, titleVisibility: .visible
        ) {
          Button("Open once", role: .destructive) { page.driver?.openStopped(address) }
          Button("Cancel", role: .cancel) {}
        } message: {
          Text("It may try to harm this device or steal your information.")
        }
    }
  }
}
