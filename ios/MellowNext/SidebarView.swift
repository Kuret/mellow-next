import SwiftUI
import UIKit

struct EngineChoice: View {
  let browser: Browsing
  let action: Action
  let target: String
  let value: String

  var body: some View {
    Menu {
      Section {
        ForEach(["Inherit", "WebKit", "Gecko", "Chromium"], id: \.self) { name in
          let label =
            name == "Inherit" ? browser.side.engineInheritance(action, target: target) : name
          Button {
            browser.edit(action, target, name)
          } label: {
            if name == value { Label(label, systemImage: "checkmark") } else { Text(label) }
          }
        }
      } header: {
        Text(verbatim: WebKitRuntime.current)
      }
      if action == .globalEngine {
        Text("This sets the default for all Spaces. This device uses WebKit.")
      } else if action == .tabEngine {
        if let requested = WebKitRuntime.requested(browser.side.item(target)) {
          Text(verbatim: requested)
        }
        Text(
          "Your choice syncs across devices. Only WebKit runs here. Linked input needs two engines on the same device."
        )
      } else {
        Text("This device uses WebKit. Your choice syncs across devices.")
      }
    } label: {
      Label(
        action == .tabEngine
          ? "Tab engine" : action == .spaceEngine ? "Space engine" : "Default engine",
        systemImage: "chevron.left.forwardslash.chevron.right")
    }
  }
}

struct TabMediaControl: View {
  let browser: Browsing
  let id: String
  var body: some View {
    let suspended = browser.mediaSuspended(in: id)
    Button(suspended ? "Resume media" : "Suspend media", systemImage: suspended ? "play" : "pause")
    {
      browser.toggleMedia(in: id)
    }
  }
}

private struct SelectedCommands: View {
  let browser: Browsing
  let pickup: TabPickup
  var body: some View {
    if pickup.picks.count > 1
      && !browser.side.essentials.contains(where: { tile in
        pickup.picks.contains(where: { $0.id == tile.id })
      })
    {
      Button("Split side by side", systemImage: "rectangle.split.2x1") {
        browser.split(pickup, stacked: false)
      }
      Button("Split top and bottom", systemImage: "rectangle.split.1x2") {
        browser.split(pickup, stacked: true)
      }
    }
    Button("New folder with selection…", systemImage: "folder.badge.plus") {
      browser.sheet = .group(pickup)
    }
    Button("Add to folder…", systemImage: "folder") { browser.sheet = .position(pickup, true) }
    Button("Choose position…", systemImage: "arrow.up.arrow.down") {
      browser.sheet = .position(pickup, false)
    }
    Divider()
    Button("Clear selection", systemImage: "xmark") { browser.resetSelection() }
    if pickup.picks.count > 1 {
      Button(role: .destructive) {
        browser.reviewClose(pickup)
      } label: {
        Label("Close selected tabs…", systemImage: "xmark")
      }
    }
  }
}

private struct TabCommands: View {
  let browser: Browsing
  let item: Row
  let side: Sidebar
  let essential: Bool
  var body: some View {
    if browser.marked.contains(item.id), let group = browser.selectionPickup {
      SelectedCommands(browser: browser, pickup: group)
    } else {
      individual
    }
  }

  @ViewBuilder private var individual: some View {
    if item.folder {
      Button("New subfolder", systemImage: "folder.badge.plus") {
        browser.sheet = .subfolder(item.id)
      }
    }
    Button("Rename", systemImage: "pencil") {
      browser.openRename(space: false, target: item.id)
    }
    if !item.folder {
      Button("Select tabs", systemImage: "checkmark.circle") { browser.mark(item) }
      Button(
        essential ? "Remove from Essentials" : "Add to Essentials", systemImage: "square.grid.2x2"
      ) {
        browser.move(
          TabPickup(item, in: side), essential ? .space : .essentials,
          essential ? side.spaceId : "")
      }
      EngineChoice(browser: browser, action: .tabEngine, target: item.id, value: item.tabEngine)
      TabMediaControl(browser: browser, id: item.id)
      if !essential {
        Button("Split with…", systemImage: "rectangle.split.2x1") {
          browser.openSplit(item)
        }
        if item.split, let split = browser.session.layout(tab: item.id) {
          let nested = split.panes.count > 2
          Button(nested ? "Swap with next pane" : "Swap panes", systemImage: "arrow.left.arrow.right") {
            browser.swapPane(split, tab: item.id)
          }
          if nested {
            Button("Remove tab from split", systemImage: "arrow.up.right") {
              browser.removeSplit(split, only: item.id)
            }
          }
          Button(nested ? "Remove entire split" : "Remove split", systemImage: "rectangle") {
            browser.removeSplit(split)
          }
        }
      }
    }
    Button("Move to…", systemImage: "folder") {
      browser.sheet = .move(TabPickup(item, in: side))
    }
    Menu("Reorder", systemImage: "arrow.up.arrow.down") {
      Button("Move up", systemImage: "arrow.up") { browser.moveRelative(.moveUp, item, in: side.spaceId) }
      Button("Move down", systemImage: "arrow.down") { browser.moveRelative(.moveDown, item, in: side.spaceId) }
      if item.depth > 0 {
        Button("Move out of folder", systemImage: "arrow.turn.up.left") {
          browser.moveRelative(.outdent, item, in: side.spaceId)
        }
      }
    }
    Divider()
    if item.folder {
      if !browser.side.rows.contains(where: { $0.parentId == item.id }) {
        Button("Remove empty folder", systemImage: "trash", role: .destructive) {
          browser.edit(.close, item.id)
        }
      }
    } else {
      Button("Close tab", systemImage: "xmark", role: .destructive) { browser.close(item.id) }
    }
  }
}

private struct SpaceList: View {
  let browser: Browsing
  let side: Sidebar
  @Environment(\.look) private var look

  func activate(_ item: Row) {
    browser.choose(side.spaceId)
    if item.folder {
      if browser.folded.contains(item.id) {
        browser.folded.remove(item.id)
      } else {
        browser.folded.insert(item.id)
        browser.pruneSelection()
      }
    } else if !browser.marked.isEmpty {
      browser.mark(item)
    } else {
      browser.select(item.id)
    }
  }

  // While tabs are marked, the selected trait follows the marks.
  // The value still identifies the tab whose page is open.
  private func state(_ item: Row) -> String {
    if item.folder { return browser.folded.contains(item.id) ? "Collapsed" : "Expanded" }
    return !browser.marked.isEmpty && browser.selected == item.id ? "Current tab" : ""
  }

  @ViewBuilder
  private func badge(_ item: Row) -> some View {
    if browser.mediaSuspended(in: item.id) {
      Image(systemName: "pause.circle").foregroundStyle(look.accent).frame(width: 20)
        .accessibilityLabel("Media suspended")
    } else {
      SiteBadge(host: item.host, icon: browser.icons.lookup(item))
    }
  }

  private func tab(_ item: Row, cell: CGSize? = nil) -> some View {
    let marked = browser.marked.contains(item.id)
    let selected = browser.marked.isEmpty ? browser.selected == item.id : marked
    let folded = browser.folded.contains(item.id)
    let compact = (cell?.width ?? .infinity) < (marked ? 104 : 78)
    return Button {
      activate(item)
    } label: {
      HStack(spacing: cell == nil ? 10 : 6) {
        if compact {
          Label {
            Text(item.title)
          } icon: {
            badge(item)
          }.labelStyle(.iconOnly)
            .overlay(alignment: .bottomTrailing) {
              if marked {
                Image(systemName: "checkmark.circle.fill").font(.caption)
                  .symbolRenderingMode(.palette).foregroundStyle(look.card, look.accent)
                  .offset(x: 5, y: 5).accessibilityHidden(true)
              }
            }
        } else {
          if item.folder {
            Image(systemName: folded ? "folder" : "folder.fill")
              .font(.system(size: 16, weight: .medium)).foregroundStyle(look.sub).frame(width: 20)
              .accessibilityLabel("Folder")
          } else {
            badge(item)
          }
          Text(item.title).font(
            .system(
              size: cell == nil ? 15 : 14, weight: selected || item.folder ? .medium : .regular)
          )
          .foregroundStyle(selected || item.folder ? look.ink : look.sub).lineLimit(1)
          Spacer(minLength: 2)
          if item.folder {
            Image(systemName: folded ? "chevron.right" : "chevron.down").font(
              .caption2.weight(.semibold)
            ).accessibilityHidden(true)
          } else if marked {
            Image(systemName: "checkmark.circle.fill").foregroundStyle(look.accent)
              .accessibilityHidden(true)
          } else if item.split && cell == nil {
            Image(systemName: "rectangle.split.2x1").font(.subheadline)
          }
        }
      }
      .padding(.leading, cell == nil ? 11 + item.sidebarIndent : 8)
      .padding(.trailing, cell == nil ? 10 : 8)
      .frame(minHeight: 44)
      .frame(width: cell?.width, height: cell?.height)
      .background(
        selected ? look.selected : Color.clear,
        in: RoundedRectangle(cornerRadius: 11, style: .continuous).inset(by: cell == nil ? 0 : 1)
      )
      .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .accessibilityValue(state(item))
    .accessibilityAddTraits(selected ? .isSelected : [])
    .contextMenu {
      TabCommands(browser: browser, item: item, side: side, essential: false)
    }
    .modifier(TabDrag(browser: browser, item: item, mapCell: cell != nil))
  }

  private func splitMap(_ map: SplitMap) -> some View {
    let active = map.cells.contains { $0.id == browser.selected }
    return ZStack(alignment: .topLeading) {
      RoundedRectangle(cornerRadius: 11, style: .continuous)
        .fill(active ? look.sub.opacity(0.10) : look.field)
      ForEach(map.cells) { cell in
        tab(cell.row, cell: cell.frame.size)
          .position(x: cell.frame.midX, y: cell.frame.midY)
      }
    }
    .frame(height: map.height)
    .accessibilityElement(children: .contain)
    .accessibilityLabel("Split tabs")
  }

  var body: some View {
    GeometryReader { area in list(width: area.size.width) }
  }

  private func list(width: CGFloat) -> some View {
    ScrollView {
      LazyVStack(spacing: 2) {
        if !side.essentials.isEmpty {
          LazyVGrid(
            columns: Array(repeating: GridItem(.flexible(), spacing: 6), count: 4), spacing: 6
          ) {
            ForEach(side.essentials, id: \.id) { item in
              let selected =
                browser.marked.isEmpty
                ? browser.selected == item.id : browser.marked.contains(item.id)
              Button {
                activate(item)
              } label: {
                SiteBadge(host: item.host, size: 24, icon: browser.icons.lookup(item))
                  .frame(maxWidth: .infinity, minHeight: 52)
                  .background(
                    selected ? look.selected : look.field,
                    in: RoundedRectangle(cornerRadius: 13, style: .continuous)
                  )
                  .overlay(
                    RoundedRectangle(cornerRadius: 13).stroke(
                      browser.marked.contains(item.id) ? look.accent : look.edge,
                      lineWidth: browser.marked.contains(item.id) ? 2 : 0.6))
              }.buttonStyle(.plain).accessibilityLabel(item.title)
                .accessibilityValue(state(item))
                .accessibilityAddTraits(selected ? .isSelected : [])
                .contextMenu {
                  TabCommands(browser: browser, item: item, side: side, essential: true)
                }
                .modifier(TabDrag(browser: browser, item: item))
                .modifier(
                  TabDrop(
                    browser: browser, line: SidebarLine(row: item, map: nil), space: side.spaceId,
                    tile: true))
            }
          }.padding(.bottom, 10)
        }
        let recovered = browser.recovered(in: side.spaceId)
        if !recovered.isEmpty {
          Text("Recovered").font(.caption.weight(.medium)).frame(
            maxWidth: .infinity, alignment: .leading
          ).padding(10)
          ForEach(recovered, id: \.self) { id in
            if let page = browser.pages[id] {
              HStack {
                Button {
                  browser.choose(side.spaceId)
                  browser.select(id)
                } label: {
                  Label(page.title, systemImage: "arrow.counterclockwise").lineLimit(1).frame(
                    maxWidth: .infinity, alignment: .leading)
                }.buttonStyle(.plain)
                if page.canReopen {
                  SymbolButton("Reopen address in a new tab", "arrow.up.right") {
                    browser.choose(side.spaceId)
                    browser.reopenAddress(id)
                  }
                }
                SymbolButton("Close local copy", "xmark") {
                  browser.choose(side.spaceId)
                  browser.close(id)
                }
              }.font(.subheadline).padding(.leading, 10)
            }
          }
          Divider()
        }
        ForEach(side.lines(folded: browser.folded, width: width, layout: browser.session.layout)) {
          line in
          Group {
            if let map = line.map {
              splitMap(map).padding(.leading, line.row.sidebarIndent)
            } else {
              tab(line.row)
            }
          }
          .modifier(TabDrop(browser: browser, line: line, space: side.spaceId, tile: false))
        }
      }
    }.scrollIndicators(.hidden)
      .onDisappear {
        if browser.drag.pickup?.space == side.spaceId { browser.drag = TabDragSession() }
      }
  }
}

// Use a real label draw and the first refresh that shows it. Constructing the
// SwiftUI hierarchy is not enough. It also contains an offscreen sidebar.
private final class TimingLabel: UILabel {
  weak var browser: Browsing?
  var mark: SidebarMark?
  private var tick: CADisplayLink?
  private var retryUntil: CFTimeInterval = 0

  override func drawText(in rect: CGRect) {
    super.drawText(in: rect)
    guard mark?.ticket != nil, tick == nil, window != nil else { return }
    let timer = CADisplayLink(target: self, selector: #selector(rendered(_:)))
    tick = timer
    // Cover a reveal or sheet animation. A permanently obscured label must
    // not keep the display link running between one-second marker updates.
    retryUntil = CACurrentMediaTime() + 0.6
    timer.add(to: .main, forMode: .common)
  }

  func stop() {
    tick?.invalidate()
    tick = nil
  }

  override func didMoveToWindow() {
    super.didMoveToWindow()
    if window == nil {
      stop()
    } else if mark?.ticket != nil {
      setNeedsDisplay()
    }
  }

  @objc private func rendered(_ sender: CADisplayLink) {
    guard sender === tick else { return }
    guard let mark, let browser else {
      stop()
      return
    }
    if browser.sidebarRefreshed(mark, visible: onScreen) || sender.timestamp >= retryUntil {
      stop()
    }
  }

  private static func hasModal(in controller: UIViewController?) -> Bool {
    guard let controller else { return false }
    if controller.presentedViewController != nil { return true }
    return controller.children.contains { hasModal(in: $0) }
  }

  private var onScreen: Bool {
    guard let window, window.isKeyWindow,
      UIApplication.shared.applicationState == .active,
      window.windowScene?.activationState == .foregroundActive,
      !Self.hasModal(in: window.rootViewController), !bounds.isEmpty,
      window.bounds.contains(convert(bounds, to: window))
    else { return false }
    if let visible = layer.presentation(), let screen = window.layer.presentation(),
      !screen.bounds.contains(visible.convert(visible.bounds, to: screen))
    {
      return false
    }
    var ancestor: UIView? = self
    while let view = ancestor {
      guard !view.isHidden, view.alpha >= 1,
        (view.layer.presentation()?.opacity ?? view.layer.opacity) >= 1
      else { return false }
      ancestor = view.superview
    }
    return true
  }
}

private struct TimingNumber: UIViewRepresentable {
  let browser: Browsing
  let mark: SidebarMark
  // Forces updateUIView on one-second TimelineView ticks while a ticket waits.
  let attempt: Date

  func makeUIView(context: Context) -> TimingLabel {
    let label = TimingLabel()
    label.isUserInteractionEnabled = false
    label.font = .preferredFont(forTextStyle: .footnote)
    label.adjustsFontForContentSizeCategory = true
    label.textAlignment = .center
    label.textColor = .secondaryLabel
    return label
  }

  func updateUIView(_ label: TimingLabel, context: Context) {
    if label.mark != mark || label.browser !== browser { label.stop() }
    label.browser = browser
    if label.text != mark.label { label.text = mark.label }
    label.mark = mark
    if mark.ticket != nil { label.setNeedsDisplay() }
  }

  static func dismantleUIView(_ label: TimingLabel, coordinator: ()) {
    label.stop()
    label.mark = nil
  }
}

private struct TimingMarker: View {
  let browser: Browsing
  let settled: Bool
  @Environment(\.scenePhase) private var phase

  var body: some View {
    TimelineView(.periodic(from: .now, by: 1)) { timeline in
      let session = browser.session
      let checking = session.sidebarCheck()?.active == true
      Group {
        if let mark = session.sidebarMark(revision: browser.side.sequence) {
          Button {
            browser.sheet = .sync
          } label: {
            if phase == .active && settled && browser.timingVisible {
              TimingNumber(browser: browser, mark: mark, attempt: timeline.date)
            } else {
              Text(mark.label).font(.footnote).foregroundStyle(.secondary)
            }
          }
          .buttonStyle(.plain)
          .frame(maxWidth: .infinity, minHeight: 44, maxHeight: 44)
          .accessibilityLabel(mark.label)
        }
      }
      .onChange(of: checking, initial: true) { _, value in
        if !value { browser.watchSidebar(false) }
      }
    }
  }
}

struct SidebarView: View {
  let browser: Browsing
  var settled = true
  @Environment(\.look) private var look

  private var paging: Binding<String> {
    Binding(get: { browser.activeSpace }, set: { browser.chooseVisible($0) })
  }

  private var structure: some View {
    HStack(spacing: 0) {
      Menu {
        if !browser.separate {
          Button("New Space", systemImage: "plus") { browser.sheet = .createSpace }
        }
        AccessControls(browser: browser)
        Button("Rename Space", systemImage: "pencil") {
          browser.openRename(space: true, target: browser.side.spaceId)
        }
        EngineChoice(
          browser: browser, action: .spaceEngine, target: browser.side.spaceId,
          value: browser.side.spaceEngine)
        SpaceFilterChoice(browser: browser)
        Divider()
        ForEach(browser.visibleSpaces, id: \.id) { space in
          Button {
            browser.chooseVisible(space.id)
          } label: {
            Label(
              space.label, systemImage: space.id == browser.activeSpace ? "checkmark" : space.symbol
            )
          }
        }
        if let space = browser.side.spaces.first(where: { $0.id == browser.side.spaceId }),
          space.empty, space.id != browser.side.spaces.first?.id
        {
          Button("Remove empty Space", systemImage: "trash", role: .destructive) {
            browser.write { try $0.removeSpace(space: space.id) }
          }
        }
      } label: {
        HStack(spacing: 8) {
          Image(
            systemName: browser.protectedSpace
              ? "lock" : browser.isolatedID != nil ? "cube" : "square.stack.3d.up"
          ).foregroundStyle(
            look.accent)
          Text(browser.side.spaceName).font(.headline.weight(.semibold)).lineLimit(1)
          Image(systemName: "chevron.down").font(.caption2.weight(.bold)).foregroundStyle(look.sub)
            .accessibilityHidden(true)
        }.padding(.leading, 9).frame(minHeight: 44)
      }.foregroundStyle(look.ink)
      Spacer(minLength: 4)
      SymbolButton("New folder", "folder.badge.plus") { browser.sheet = .newFolder }
      SymbolButton(
        browser.docked ? "Collapse sidebar" : "Hide sidebar",
        browser.prefs.rightSide ? "sidebar.right" : "sidebar.left"
      ) {
        if browser.docked { browser.settings { $0.compact = true } }
        browser.reveal = false
      }
    }
  }

  private var locations: some View {
    let url = browser.active?.url ?? browser.row?.url
    let host = url.flatMap { webAddress(url: $0)?.host }
    let insecure = url?.hasPrefix("http://") == true
    return HStack(spacing: 6) {
      if browser.active != nil {
        SymbolButton("Page protections", insecure ? "exclamationmark.triangle" : "shield") {
          browser.sheet = .protections
        }
        .background(look.field, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
      }
      Button {
        browser.sheet = browser.addressPanel
      } label: {
        HStack(spacing: 9) {
          if insecure && browser.active == nil {
            Image(systemName: "exclamationmark.triangle").foregroundStyle(.orange)
              .accessibilityLabel("HTTP")
          } else if browser.active == nil {
            Image(systemName: "magnifyingglass")
          }
          Text(host ?? "Search or enter an address")
            .font(.system(size: 14)).lineLimit(1).truncationMode(host == nil ? .tail : .head)
          Spacer(minLength: 0)
        }.padding(.horizontal, 13).frame(minHeight: 44)
          .background(look.field, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
          .overlay(RoundedRectangle(cornerRadius: 12).stroke(look.edge, lineWidth: 0.6))
      }
      .buttonStyle(.plain).accessibilityLabel("Address and search")
      .accessibilityValue((insecure ? "HTTP " : "") + (host ?? ""))
      SymbolButton("New tab", "plus") { browser.sheet = browser.newTabPanel }
        .accessibilityIdentifier("sidebar.new-tab")
        .background(look.field, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
  }

  private var syncColor: Color {
    if !browser.side.paired { return look.sub }
    if !browser.side.connected { return .orange }
    return browser.side.pending == 0 ? .green : look.accent
  }

  private var tools: some View {
    let active = browser.active
    return HStack(spacing: 0) {
      SymbolButton("Back", "chevron.left", enabled: active?.back == true) { active?.driver?.back() }
      SymbolButton("Forward", "chevron.right", enabled: active?.forward == true) {
        active?.driver?.forward()
      }
      SymbolButton(
        active?.loading == true ? "Stop" : "Reload",
        active?.loading == true ? "xmark" : "arrow.clockwise", enabled: active != nil
      ) {
        if active?.loading == true { active?.driver?.stop() } else { active?.driver?.reload() }
      }
      Spacer(minLength: 0)
      Button {
        browser.sheet = .sync
      } label: {
        Circle().fill(syncColor).frame(width: 8, height: 8)
          .frame(width: 44, height: 44).contentShape(Rectangle())
      }.accessibilityLabel("Sync").accessibilityValue(browser.side.status)
      Menu {
        Button("Start page", systemImage: "house") { browser.home() }
        Button("Reopen closed tab", systemImage: "arrow.uturn.backward") { browser.restore() }
        Button("History", systemImage: "clock") { browser.sheet = .history }
        if !browser.pendingMoves.isEmpty {
          Button("Unfinished moves", systemImage: "folder") { browser.sheet = .unfinished }
        }
        if let active {
          Button("Find on page", systemImage: "magnifyingglass") { browser.sheet = .find }
          if !browser.protectedSpace, let link = URL(string: active.url) { ShareLink(item: link) }
          Button("Close tab", systemImage: "xmark") { browser.close(browser.selected) }
        }
        if !browser.docked && browser.wide {
          Button("Dock sidebar", systemImage: "sidebar.left") {
            browser.reveal = false
            browser.settings { $0.compact = false }
          }
        }
        if browser.separate { AccessControls(browser: browser) }
        Button("Settings", systemImage: "gearshape") { browser.sheet = .settings }
      } label: {
        Image(systemName: "ellipsis").font(.title3.weight(.medium))
          .frame(width: 44, height: 44).contentShape(Rectangle())
      }.accessibilityLabel("Menu")
    }
  }

  var body: some View {
    VStack(spacing: 5) {
      if let pickup = browser.selectionPickup {
        HStack {
          SymbolButton("Clear selection", "xmark") { browser.resetSelection() }
          Text("\(pickup.picks.count) selected").font(.headline).foregroundStyle(look.ink)
          Spacer()
          Menu {
            SelectedCommands(browser: browser, pickup: pickup)
          } label: {
            Image(systemName: "ellipsis").frame(width: 44, height: 44)
          }.accessibilityLabel("Selection options")
        }
      } else {
        structure
      }
      let spaces = browser.visibleSpaces
      TabView(selection: paging) {
        ForEach(spaces, id: \.id) { space in
          Group {
            if space.id == browser.activeSpace {
              SpaceList(browser: browser, side: browser.side)
            } else if space.kind == .ordinary && !browser.separate {
              SpaceList(browser: browser, side: browser.session.workspace(space: space.id))
            } else {
              Label(space.label, systemImage: space.symbol).frame(
                maxWidth: .infinity, maxHeight: .infinity)
            }
          }.tag(space.id)
        }
      }.tabViewStyle(.page(indexDisplayMode: .never))
      if spaces.count > 1 {
        ScrollViewReader { reader in
          ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 3) {
              ForEach(spaces, id: \.id) { space in
                let current = space.id == browser.activeSpace
                Button {
                  browser.chooseVisible(space.id)
                } label: {
                  Group {
                    if space.kind == .ordinary {
                      Text(String(space.label.prefix(1)).uppercased()).font(
                        .subheadline.weight(.semibold))
                    } else {
                      Image(systemName: space.symbol)
                    }
                  }.frame(width: 35, height: 35)
                    .background(
                      current ? look.sub.opacity(0.14) : Color.clear,
                      in: RoundedRectangle(cornerRadius: 11)
                    )
                    .frame(width: 44, height: 44)
                }.accessibilityLabel(space.label)
                  .accessibilityAddTraits(current ? .isSelected : [])
                  .id(space.id)
              }
            }
          }.fixedSize(horizontal: false, vertical: true)
            .onChange(of: browser.activeSpace, initial: true) { _, id in
              reader.scrollTo(id, anchor: .center)
            }
        }
      }
      if browser.checkingSidebar { TimingMarker(browser: browser, settled: settled) }
      locations
      tools
    }
    .foregroundStyle(look.sub)
    .padding(.horizontal, 10).padding(.vertical, 6)
    .background(look.wash)
  }
}

extension SpaceChoice {
  var symbol: String {
    switch kind {
    case .ordinary: "square.stack.3d.up"
    case .isolated: "cube"
    case .protected: "lock"
    }
  }
}
