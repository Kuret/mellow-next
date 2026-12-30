import SwiftUI

struct ZenPanel: View {
  let browser: Browsing
  @State private var current = Set<String>()
  @State private var deleteCopy = false

  @ViewBuilder private func collected(_ millis: UInt64?) -> some View {
    if let millis, millis < 253_402_300_800_000 {
      Text(
        Date(timeIntervalSince1970: Double(millis) / 1000).formatted(
          date: .long, time: .shortened)
      )
      .foregroundStyle(.secondary)
    }
  }

  private func addressChoice(_ pin: ZenPin, latest: Bool) -> some View {
    let checked = current.contains(pin.tab) == latest
    return Button {
      if latest { current.insert(pin.tab) } else { current.remove(pin.tab) }
    } label: {
      HStack(spacing: 12) {
        Image(systemName: checked ? "checkmark.circle.fill" : "circle")
        VStack(alignment: .leading, spacing: 4) {
          Text(latest ? "Current" : "Pinned").font(.caption).foregroundStyle(.secondary)
          Text(verbatim: latest ? pin.currentUrl : pin.pinnedUrl).font(.subheadline)
            .foregroundStyle(.primary).textSelection(.enabled)
        }
      }
    }.accessibilityAddTraits(checked ? .isSelected : [])
  }

  private var destinations: some View {
    List {
      Section {
        ForEach(browser.session.protectedSpaces(), id: \.id) { entry in
          Button(entry.label, systemImage: "lock") { browser.protectZen(entry) }
        }
        Button("New protected Space", systemImage: "plus") { browser.protectZen() }
      } footer: {
        Text(
          "Unlock or create a protected Space to review the snapshot. Only the selected Space can receive this import."
        )
      }
    }.navigationTitle("Choose a protected Space")
  }

  private func sources(_ report: ZenReport) -> some View {
    List {
      if let target = report.destination {
        LabeledContent("Destination", value: target)
      }
      Section("Choose what to import") {
        ForEach(report.sources.indices, id: \.self) { i in
          let source = report.sources[i]
          Button {
            browser.selectZenSource(i)
          } label: {
            HStack {
              VStack(alignment: .leading, spacing: 5) {
                Text(verbatim: source.label).foregroundStyle(.primary)
                Text(verbatim: source.detail).foregroundStyle(.secondary).font(.footnote)
              }
              Spacer()
              Image(systemName: "chevron.right").foregroundStyle(.secondary)
            }
          }
        }
      }
    }
  }

  private func review(_ report: ZenReport) -> some View {
    List {
      Section {
        collected(report.collectedMs)
        if let target = report.destination {
          if let source = report.source {
            LabeledContent("Source", value: source)
            LabeledContent("Destination", value: target)
          } else {
            Text("This snapshot has no containers or locked Spaces you can import into \(target).")
          }
        } else {
          LabeledContent("Spaces", value: String(report.spaces))
        }
        LabeledContent("Folders", value: String(report.folders))
        LabeledContent("Tabs", value: String(report.tabs))
        LabeledContent("Essentials", value: String(report.essentials))
        LabeledContent("Splits", value: String(report.splits))
      } header: {
        Text(report.canImport ? "New items" : "Nothing new to import")
      }
      if let added = report.openTabs {
        Section("Session file") {
          collected(report.openCollectedMs)
          LabeledContent("New tabs", value: String(added))
        }
      }
      if report.existing > 0 || report.protectedNote != nil || report.skippedNote != nil {
        Section("Skipped") {
          if report.existing > 0 {
            LabeledContent("Already imported or closed here", value: String(report.existing))
          }
          if let note = report.protectedNote { Text(note) }
          if let note = report.skippedNote { Text(note) }
        }
      }
      if !browser.separate && report.protectedNote != nil && !browser.zenFiles.isEmpty {
        Section {
          NavigationLink("Review in a protected Space") { destinations }
        } footer: {
          Text("For containers, open an isolated Space and choose Import from Zen there.")
        }
      }
      // With a session file the open tabs were read, so the hint is stale.
      if report.onlyPins && report.openTabs == nil {
        Text(
          "The only new tabs were pinned in Zen. Zen may have saved ordinary tabs in a separate session file."
        )
      }
      ForEach(report.pins, id: \.tab) { pin in
        Section("Which address should this pin keep?") {
          addressChoice(pin, latest: false)
          addressChoice(pin, latest: true)
        }
      }
      if report.canImport {
        Section {
          Text(
            report.paired
              ? "Imported tabs sync to paired devices. Pages load when you select them."
              : "Imported tabs stay on this device. Pages load when you select them.")
          Text(
            "Importing saves your current sidebar as the recovery copy and replaces any earlier copy. Use synthetic data only."
          )
          Button("Import") { browser.importZen(current) }
        }
      }
    }
  }

  private func previous(_ saved: Sidebar) -> some View {
    List {
      Section {
        Picker(
          "Space",
          selection: Binding(
            get: { saved.spaceId },
            set: { browser.showBeforeImport($0) }
          )
        ) {
          ForEach(saved.spaces, id: \.id) { space in Text(space.name).tag(space.id) }
        }
      } footer: {
        Text("Select an address to open a new tab in the current Space.")
      }
      if saved.essentials.isEmpty && saved.rows.isEmpty { Text("This Space was empty.") }
      ForEach(saved.essentials + saved.rows, id: \.id) { row in
        Group {
          if row.folder {
            Label(row.title, systemImage: "folder")
          } else {
            Button {
              browser.submit(row.url)
            } label: {
              VStack(alignment: .leading, spacing: 5) {
                Text(row.title).lineLimit(1)
                Text(verbatim: row.url).font(.footnote).foregroundStyle(.secondary).lineLimit(1)
              }
            }
          }
        }.padding(.leading, CGFloat(min(8, row.depth)) * 12)
      }
      Section {
        Button("Delete copy…", role: .destructive) { deleteCopy = true }
          .confirmationDialog(
            "Delete the recovery copy from this device?", isPresented: $deleteCopy,
            titleVisibility: .visible
          ) {
            Button("Delete permanently", role: .destructive) { browser.deleteBeforeImport() }
          } message: {
            Text("Your current tabs and Spaces will stay as they are.")
          }
      }
    }
  }

  @ViewBuilder var body: some View {
    switch browser.transfer {
    case .review(let report):
      if report.sources.isEmpty { review(report).id(report.ticket) } else { sources(report) }
    case .previous(let saved): previous(saved)
    case .problem(let error): Text(error).padding(25)
    case .loading, nil: ProgressView()
    }
  }
}
