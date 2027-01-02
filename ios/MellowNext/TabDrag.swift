import SwiftUI
import UniformTypeIdentifiers

private let sidebarRow = UTType(exportedAs: "app.mellownext.sidebar-row", conformingTo: .data)

struct TabDrag: ViewModifier {
  let browser: Browsing
  let item: Row
  var mapCell = false
  @Environment(\.look) private var look

  func body(content: Content) -> some View {
    content
      .onDrag {
        let data = browser.drag.begin(browser.pickup(item, mapCell: mapCell))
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
  }
}

struct TabDrop: ViewModifier {
  let browser: Browsing
  let line: SidebarLine
  let space: String
  let tile: Bool
  @State private var size = CGSize.zero
  @State private var marker: DropTarget?
  @Environment(\.layoutDirection) private var direction
  @Environment(\.look) private var look

  func body(content: Content) -> some View {
    content
      .contentShape(Rectangle())
      .background {
        GeometryReader { proxy in
          Color.clear.onAppear { size = proxy.size }.onChange(of: proxy.size) { _, value in
            size = value
          }
        }
      }
      .overlay {
        if let marker, browser.drag.pickup != nil {
          indicator(marker).allowsHitTesting(false)
        }
      }
      .onDrop(
        of: [sidebarRow],
        delegate: PlaceRow(
          browser: browser, line: line, space: space, tile: tile,
          rtl: direction == .rightToLeft, size: size, marker: $marker)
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
        .frame(
          maxWidth: .infinity, maxHeight: .infinity, alignment: action == .before ? .top : .bottom)
    }
  }
}

@MainActor private struct PlaceRow: DropDelegate {
  let browser: Browsing
  let line: SidebarLine
  let space: String
  let tile: Bool
  let rtl: Bool
  let size: CGSize
  @Binding var marker: DropTarget?

  private func target(_ info: DropInfo) -> (placement: DropTarget, anchor: String)? {
    guard let pickup = browser.drag.pickup, pickup.space == space, pickup.current(in: browser.side),
      let destination = line.destination(
        for: pickup, tile: tile, rtl: rtl, at: info.location, size: size),
      !pickup.excludes(in: browser.side).contains(destination.anchor)
    else { return nil }
    return destination
  }

  func validateDrop(info: DropInfo) -> Bool {
    info.hasItemsConforming(to: [sidebarRow]) && target(info) != nil
  }

  func dropEntered(info: DropInfo) { marker = target(info)?.placement }

  func dropUpdated(info: DropInfo) -> DropProposal? {
    marker = target(info)?.placement
    return DropProposal(operation: marker == nil ? .forbidden : .move)
  }

  func dropExited(info: DropInfo) { marker = nil }

  func performDrop(info: DropInfo) -> Bool {
    marker = nil
    let providers = info.itemProviders(for: [sidebarRow])
    guard providers.count == 1, let provider = providers.first,
      let destination = target(info), let expected = browser.drag.pickup?.token
    else { return false }
    provider.loadDataRepresentation(forTypeIdentifier: sidebarRow.identifier) { data, _ in
      Task { @MainActor in
        if let source = browser.drag.claim(data, for: expected) {
          browser.place(source, destination.placement, destination.anchor)
        }
      }
    }
    return true
  }
}
struct RevealDropArea: ViewModifier {
  let browser: Browsing

  func body(content: Content) -> some View {
    content.onDrop(of: [sidebarRow], delegate: UncoverPage(browser: browser))
  }
}

@MainActor private struct UncoverPage: DropDelegate {
  let browser: Browsing

  func validateDrop(info: DropInfo) -> Bool {
    guard info.hasItemsConforming(to: [sidebarRow]), let pickup = browser.drag.pickup else {
      return false
    }
    return browser.panes.contains { browser.splitDestination(pickup, on: $0) != nil }
  }

  func dropEntered(info: DropInfo) {
    if validateDrop(info: info) { browser.reveal = false }
  }

  func performDrop(info: DropInfo) -> Bool { false }
}

struct PaneDrop: ViewModifier {
  let browser: Browsing
  let id: String
  @Environment(\.look) private var look
  @State private var size = CGSize.zero
  @State private var marker: SplitEdge?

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
        if let marker, let pickup = browser.drag.pickup,
          browser.splitDestination(pickup, on: id) != nil
        {
          let horizontal = marker == .left || marker == .right
          let rect = RoundedRectangle(cornerRadius: 12, style: .continuous)
          rect.fill(look.accent.opacity(0.18))
            .overlay(rect.strokeBorder(look.accent, lineWidth: 2))
            .padding(5)
            .frame(
              width: size.width * (horizontal ? 0.5 : 1),
              height: size.height * (horizontal ? 1 : 0.5)
            )
            .position(
              x: size.width * (marker == .left ? 0.25 : marker == .right ? 0.75 : 0.5),
              y: size.height * (marker == .top ? 0.25 : marker == .bottom ? 0.75 : 0.5)
            ).allowsHitTesting(false)
        }
      }
      .onDrop(
        of: [sidebarRow], delegate: SplitPane(browser: browser, id: id, size: size, marker: $marker)
      )
      .onDisappear { marker = nil }
  }
}

@MainActor private struct SplitPane: DropDelegate {
  let browser: Browsing
  let id: String
  let size: CGSize
  @Binding var marker: SplitEdge?

  private func target(_ info: DropInfo) -> (TabPickup, TabPick, SplitEdge)? {
    guard size.width > 0, size.height > 0, let pickup = browser.drag.pickup,
      let anchor = browser.splitDestination(pickup, on: id),
      let edge = splitEdge(
        x: Float(info.location.x / size.width), y: Float(info.location.y / size.height))
    else { return nil }
    return (pickup, anchor, edge)
  }

  func validateDrop(info: DropInfo) -> Bool {
    info.hasItemsConforming(to: [sidebarRow]) && target(info) != nil
  }

  func dropEntered(info: DropInfo) { marker = target(info)?.2 }

  func dropUpdated(info: DropInfo) -> DropProposal? {
    marker = target(info)?.2
    return DropProposal(operation: marker == nil ? .forbidden : .move)
  }

  func dropExited(info: DropInfo) { marker = nil }

  func performDrop(info: DropInfo) -> Bool {
    marker = nil
    let providers = info.itemProviders(for: [sidebarRow])
    guard providers.count == 1, let provider = providers.first,
      let (source, anchor, edge) = target(info)
    else { return false }
    provider.loadDataRepresentation(forTypeIdentifier: sidebarRow.identifier) { data, _ in
      Task { @MainActor in
        if let pickup = browser.drag.claim(data, for: source.token) {
          browser.dock(pickup, on: anchor, edge: edge)
        }
      }
    }
    return true
  }
}
