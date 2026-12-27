import SwiftUI

struct ZenPanel: View {
  let browser: Browsing
  @State private var current = Set<String>()
  @State private var deleteCopy = false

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

  private func review(_ report: ZenReport) -> some View {
    List {
      Section {
        if let millis = report.collectedMs, millis < 253_402_300_800_000 {
          Text(
            Date(timeIntervalSince1970: Double(millis) / 1000).formatted(
              date: .long, time: .shortened)
          )
          .foregroundStyle(.secondary)
        }
        LabeledContent("Spaces", value: String(report.spaces))
        LabeledContent("Folders", value: String(report.folders))
        LabeledContent("Tabs", value: String(report.tabs))
        LabeledContent("Essentials", value: String(report.essentials))
        LabeledContent("Splits", value: String(report.splits))
      } header: {
        Text(report.canImport ? "New items" : "Nothing new to import")
      }
      if report.existing > 0 || report.protectedSpaces + report.protectedTabs > 0
        || report.skippedSpaces + report.skippedFolders + report.skippedTabs + report.skippedSplits
          > 0
      {
        Section("Skipped") {
          if report.existing > 0 {
            LabeledContent("Already imported or closed here", value: String(report.existing))
          }
          if report.protectedSpaces + report.protectedTabs > 0 {
            Text(
              "Private, locked or container data · Spaces \(report.protectedSpaces) · Tabs \(report.protectedTabs)"
            )
          }
          if report.skippedSpaces + report.skippedFolders + report.skippedTabs
            + report.skippedSplits > 0
          {
            Text(
              "Unsupported or incomplete · Spaces \(report.skippedSpaces) · Folders \(report.skippedFolders) · Tabs \(report.skippedTabs) · Splits \(report.skippedSplits)"
            )
          }
        }
      }
      if report.onlyPins {
        Text(
          "The only new tabs here were pinned in Zen. Zen may have saved ordinary tabs in a separate session file."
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
    case .review(let report): review(report)
    case .previous(let saved): previous(saved)
    case .problem(let error): Text(error).padding(25)
    case .loading, nil: ProgressView()
    }
  }
}
