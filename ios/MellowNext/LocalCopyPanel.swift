import SwiftUI

extension LocalGroup {
  fileprivate var counts: String {
    var parts: [String] = []
    for (n, label) in [(tabs, "tab"), (folders, "folder"), (splits, "split")] where n > 0 {
      parts.append("\(n) \(label)" + (n == 1 ? "" : "s"))
    }
    if skipped > 0 { parts.append("\(skipped) skipped") }
    return parts.joined(separator: " · ")
  }

  fileprivate var target: String {
    if essentials { return "Add to synced Essentials" }
    let label = createSpace ? "New Space" : "Add to Space"
    return "\(label) · \(destination)" + (engine == "Inherit" ? "" : " · \(engine)")
  }
}

struct LocalCopyPanel: View {
  let browser: Browsing
  @Environment(\.look) private var look

  private func choose(_ index: LocalIndex) -> some View {
    let offered = index.groups.indices.filter {
      index.groups[$0].tabs > 0 || index.groups[$0].folders > 0
    }
    return List {
      if offered.isEmpty {
        Section {
          Text("No new local tabs or folders").font(.headline)
          Text(
            "You can copy ordinary Spaces and Essentials. Items you already copied stay as they are, even if you closed them in sync."
          )
        }
      } else {
        Text("Choose a Space or Essentials to review. Originals stay on this device.")
        ForEach(offered, id: \.self) { position in
          let group = index.groups[position]
          Button {
            browser.reviewLocalGroup(position)
          } label: {
            Label {
              VStack(alignment: .leading, spacing: 4) {
                Text(group.name)
                Text(group.counts).font(.footnote).foregroundStyle(look.sub)
              }
            } icon: {
              Image(systemName: group.essentials ? "star" : "square.stack")
            }
          }
        }
      }
    }
  }

  private func row(_ item: LocalItem) -> some View {
    Label {
      VStack(alignment: .leading, spacing: 4) {
        Text(item.title).font(.body.weight(.medium))
        Group {
          if !item.parent.isEmpty { Text("In \(item.parent)") }
          if item.engine != "" && item.engine != "Inherit" { Text(item.engine) }
          if item.split > 0 { Text("Split \(item.split)") }
          if !item.url.isEmpty { Text(verbatim: item.url) }
        }.font(.footnote).foregroundStyle(look.sub)
      }.fixedSize(horizontal: false, vertical: true)
    } icon: {
      Image(systemName: item.folder ? "folder" : "globe")
    }.padding(.leading, CGFloat(min(item.depth, 6)) * 8)
  }

  private func review(_ items: LocalReview) -> some View {
    List {
      Section {
        Text(items.group.name + " · " + items.group.counts)
        Text(items.group.target).font(.headline)
        Text(
          "Linked devices will receive the names and full addresses below. Check the links for private information. Sign-ins and history stay local."
        )
        if items.group.skipped > 0 {
          Text(
            "Previously copied items are skipped. New items are also skipped when their folder was closed or moved to another Space."
          )
        }
      }
      ForEach(items.items.indices, id: \.self) { i in row(items.items[i]) }
      Section {
        Button("Copy to sync") { browser.confirmLocalCopy() }
      }
    }.toolbar {
      ToolbarItem(placement: .confirmationAction) {
        Button("Back") { browser.listLocalTabs() }
      }
    }
  }

  @ViewBuilder var body: some View {
    switch browser.localCopy?.content {
    case .choices(let index): choose(index)
    case .review(let items): review(items)
    case nil: ProgressView()
    }
  }
}
