import SwiftUI
import UniformTypeIdentifiers

private let sidebarRow = UTType(exportedAs: "app.mellownext.sidebar-row", conformingTo: .data)

struct TabDrag: ViewModifier {
  let browser: Browsing
  let item: Row
  let space: String
  let tile: Bool
  @Binding var drag: TabDragSession
  @State private var size = CGSize.zero
  @State private var marker: DropTarget?
  @Environment(\.layoutDirection) private var direction
  @Environment(\.look) private var look

  func body(content: Content) -> some View {
    content
      .background {
        GeometryReader { proxy in
          Color.clear.onAppear { size = proxy.size }.onChange(of: proxy.size) { _, value in
            size = value
          }
        }
      }
      .overlay {
        if let marker, drag.pickup != nil {
          indicator(marker).allowsHitTesting(false)
        }
      }
      .onDrag {
        let data = drag.begin(item, in: space)
        let provider = NSItemProvider()
        provider.registerDataRepresentation(
          forTypeIdentifier: sidebarRow.identifier, visibility: .ownProcess
        ) { completion in
          completion(data, nil)
          return nil
        }
        return provider
      } preview: {
        Image(systemName: item.folder ? "folder" : "doc")
          .imageScale(.large).padding(14).foregroundStyle(look.ink)
          .background(look.card, in: RoundedRectangle(cornerRadius: 12))
      }
      .onDrop(
        of: [sidebarRow],
        delegate: PlaceRow(
          browser: browser, anchor: item, space: space, tile: tile,
          rtl: direction == .rightToLeft, size: size, drag: $drag, marker: $marker)
      )
      .onDisappear { marker = nil }
  }

  @ViewBuilder private func indicator(_ action: DropTarget) -> some View {
    if action == .inside {
      RoundedRectangle(cornerRadius: 11).stroke(look.accent, lineWidth: 2)
    } else if tile {
      Capsule().fill(look.accent).frame(width: 3)
        .frame(maxWidth: .infinity, alignment: action == .before ? .leading : .trailing)
    } else {
      Capsule().fill(look.accent).frame(height: 3)
        .frame(maxHeight: .infinity, alignment: action == .before ? .top : .bottom)
    }
  }
}

@MainActor private struct PlaceRow: DropDelegate {
  let browser: Browsing
  let anchor: Row
  let space: String
  let tile: Bool
  let rtl: Bool
  let size: CGSize
  @Binding var drag: TabDragSession
  @Binding var marker: DropTarget?

  private func target(_ info: DropInfo) -> DropTarget? {
    guard let pickup = drag.pickup, pickup.space == space, pickup.current(in: browser.side),
      !pickup.excludes(in: browser.side).contains(anchor.id)
    else { return nil }
    return pickup.target(on: anchor, tile: tile, rtl: rtl, at: info.location, size: size)
  }

  func validateDrop(info: DropInfo) -> Bool {
    info.hasItemsConforming(to: [sidebarRow]) && target(info) != nil
  }

  func dropEntered(info: DropInfo) { marker = target(info) }

  func dropUpdated(info: DropInfo) -> DropProposal? {
    marker = target(info)
    return DropProposal(operation: marker == nil ? .forbidden : .move)
  }

  func dropExited(info: DropInfo) { marker = nil }

  func performDrop(info: DropInfo) -> Bool {
    marker = nil
    let providers = info.itemProviders(for: [sidebarRow])
    guard providers.count == 1, let provider = providers.first,
      let placement = target(info), let expected = drag.pickup?.token
    else { return false }
    provider.loadDataRepresentation(forTypeIdentifier: sidebarRow.identifier) { data, _ in
      Task { @MainActor in
        if let source = drag.claim(data, for: expected) {
          browser.place(source, placement, anchor.id)
        }
      }
    }
    return true
  }
}
