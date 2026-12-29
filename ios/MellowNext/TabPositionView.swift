import SwiftUI

struct TabPositionView: View {
  let browser: Browsing
  // Keep the original revision across re-renders of the parent navigation link.
  @State var pickup: TabPickup
  @State private var placement: DropTarget

  init(browser: Browsing, pickup: TabPickup, inside: Bool = false) {
    self.browser = browser
    _pickup = State(initialValue: pickup)
    _placement = State(initialValue: inside ? .inside : .before)
  }
  @State private var query = ""

  var body: some View {
    let side = browser.side
    let matches = pickup.choices(in: side, for: placement, matching: query)
    List {
      if pickup.current(in: side), let selected = side.item(pickup.source) {
        Section {
          Picker("Position", selection: $placement) {
            Text("Before").tag(DropTarget.before)
            Text("After").tag(DropTarget.after)
            Text("Inside folder").tag(DropTarget.inside)
          }
          .pickerStyle(.segmented)
        } header: {
          Text(pickup.picks.count > 1 ? "\(pickup.picks.count) selected" : "Move \(selected.title)")
            .textCase(nil).lineLimit(2)
        }
        let tiles = Set(side.essentials.map(\.id))
        ForEach(matches, id: \.id) { item in
          Button {
            browser.place(pickup, placement, item.id)
          } label: {
            HStack(spacing: 12) {
              if item.folder {
                Image(systemName: "folder").frame(width: 20)
              } else {
                SiteBadge(host: item.host, icon: browser.icons.lookup(item))
              }
              VStack(alignment: .leading, spacing: 4) {
                Text(item.title).lineLimit(1)
                let group = tiles.contains(item.id) ? "Essentials" : side.item(item.parentId)?.title
                let detail = [group, item.host].compactMap { $0 }.filter { !$0.isEmpty }.joined(
                  separator: " · ")
                if !detail.isEmpty {
                  Text(detail).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
              }
            }
          }
        }
        if matches.isEmpty {
          if query.isEmpty {
            Text(
              placement == .inside
                ? "No other folders in this Space." : "No other tabs or folders in this Space.")
          } else {
            ContentUnavailableView.search(text: query)
          }
        }
      } else {
        Text("This tab or folder moved or closed. Select it again to move it.")
      }
    }
    .searchable(text: $query, prompt: "Search tabs and folders")
    .navigationTitle("Choose position")
  }
}
