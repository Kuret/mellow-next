import Foundation

/// Only the opaque, one-use token is handed to the system drag session.
/// All tab data stays inside this Space until the move commits.
struct TabPickup: Hashable, Sendable {
  let source: String
  let originalPosition: String
  let originalGrids: [String]
  let space: String
  let folder: Bool
  let token = UUID()
  let picks: [TabPick]
  let movingMap: Bool
  let revision: String?

  init(
    _ row: Row, in side: Sidebar, picks: [TabPick] = [], revision: String? = nil,
    mapCell: Bool = false
  ) {
    movingMap = mapCell && row.split && picks.isEmpty
    self.picks = movingMap ? side.rows.filter { $0.gridId == row.gridId }.map(\.pick) : picks
    self.revision = revision
    source = row.id
    originalPosition = row.positionId
    originalGrids = side.grids(under: row)
    space = side.spaceId
    folder = row.folder
  }

  func current(in side: Sidebar) -> Bool {
    guard !side.locked && space == side.spaceId && side.item(source)?.positionId == originalPosition
    else { return false }
    if picks.isEmpty { return true }
    let selected = Set(picks.map { $0.id })
    let rows = (side.essentials + side.rows).filter { !$0.folder && selected.contains($0.id) }
    // A changed split matters only if this destination would break it.
    return rows.elementsEqual(picks) { $0.id == $1.id && $0.positionId == $1.positionId }
  }

  var pick: TabPick {
    TabPick(id: source, positionId: originalPosition, gridIds: originalGrids)
  }

  var tabs: [TabPick] {
    if folder { return [] }
    // A sidebar move carries the whole map. A drop onto a page uses
    // just the touched pane unless the user marked tabs explicitly.
    return movingMap || picks.isEmpty ? [pick] : picks
  }

  // The core compares the position and splits from pickup with the current ones.
  func place(in core: Session, _ placement: DropTarget, _ anchor: String) throws {
    try core.placeSeenRow(
      source: pick, sourceSpace: space, placement: placement, anchor: anchor)
  }

  func excludes(in side: Sidebar) -> Set<String> {
    var excluded = Set(picks.map { $0.id })
    excluded.insert(source)
    if folder { excluded.formUnion(side.descendants(of: source).map(\.id)) }
    return excluded
  }

  func choices(in side: Sidebar, for placement: DropTarget, matching raw: String) -> [Row] {
    guard current(in: side) else { return [] }
    let query = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    let exclude = excludes(in: side)
    let tiles = folder || placement == .inside ? [] : side.essentials
    return (tiles + side.rows).filter { row in
      !exclude.contains(row.id) && (placement != .inside || row.folder)
        && (query.isEmpty || row.title.localizedCaseInsensitiveContains(query)
          || row.url.localizedCaseInsensitiveContains(query))
    }
  }

  func target(on row: Row, tile: Bool, rtl: Bool, at point: CGPoint, size: CGSize) -> DropTarget? {
    guard row.id != source, !picks.contains(where: { $0.id == row.id }), size.height > 0,
      size.width > 0
    else { return nil }
    if tile {
      if folder { return nil }
      return ((point.x < size.width / 2) != rtl) ? .before : .after
    }
    let fraction = point.y / size.height
    if row.folder && (0.22...0.78).contains(fraction) { return .inside }
    return fraction < 0.5 ? .before : .after
  }
}

/// The tab, Space and layout shown when Split with… opened. The core compares
/// all three before it adds the chosen tab.
struct SplitSource: Hashable, Sendable {
  let space: String
  let tab: TabPick
  let revision: String?
}

struct TabDragSession {
  private(set) var pickup: TabPickup?

  mutating func begin(_ row: Row, in side: Sidebar) -> Data {
    begin(TabPickup(row, in: side))
  }

  mutating func begin(_ source: TabPickup) -> Data {
    pickup = source
    return Data(source.token.uuidString.utf8)
  }

  mutating func claim(_ data: Data?, for expected: UUID) -> TabPickup? {
    guard let source = pickup, source.token == expected, data == Data(expected.uuidString.utf8)
    else { return nil }
    pickup = nil
    return source
  }
}

extension Row {
  var pick: TabPick {
    TabPick(id: id, positionId: positionId, gridIds: gridId.isEmpty ? [] : [gridId])
  }
}

extension Sidebar {
  // Folded folders keep their rows here, so their tabs count too.
  func descendants(of folder: String) -> ArraySlice<Row> {
    guard let index = rows.firstIndex(where: { $0.id == folder && $0.folder }) else { return [] }
    let depth = rows[index].depth
    return rows[(index + 1)...].prefix { $0.depth > depth }
  }

  /// The splits a row showed at pickup: its own, or those of every tab in a folder.
  func grids(under row: Row) -> [String] {
    var seen = Set<String>()
    let shown = row.folder ? descendants(of: row.id).map(\.gridId) : [row.gridId]
    return shown.filter { !$0.isEmpty && seen.insert($0).inserted }
  }
}

extension Browsing {
  func resetSelection() {
    marked.removeAll()
    drag = TabDragSession()
  }

  func pruneSelection() {
    if marked.isEmpty { return }
    let visible = (side.essentials + side.visible(folded)).filter { !$0.folder }.map(\.id)
    marked.formIntersection(visible)
  }

  func mark(_ row: Row) {
    guard !row.folder, !side.locked, side.item(row.id) != nil else { return }
    if marked.remove(row.id) == nil { marked.insert(row.id) }
    if !docked { reveal = true }
  }

  func pickup(_ row: Row, mapCell: Bool = false) -> TabPickup {
    let group: [TabPick] =
      !row.folder && marked.contains(row.id)
      ? (side.essentials + side.rows).filter { marked.contains($0.id) && !$0.folder }.map(\.pick)
      : []
    return TabPickup(row, in: side, picks: group, revision: layout?.revision, mapCell: mapCell)
  }

  var selectionPickup: TabPickup? {
    guard !marked.isEmpty,
      let one = (side.essentials + side.rows).first(where: { marked.contains($0.id) })
    else { return nil }
    return pickup(one)
  }

  func group(_ pickup: TabPickup, title: String) {
    guard pickup.current(in: side), !pickup.picks.isEmpty else { return }
    let parents = Set(pickup.picks.compactMap { side.item($0.id)?.parentId })
    createFolder(title, under: parents.count == 1 ? parents.first ?? "" : "", picks: pickup.picks)
  }

  func split(_ pickup: TabPickup, stacked: Bool) {
    guard pickup.current(in: side), pickup.picks.count > 1 else { return }
    let active = selected
    write({ core in
      try core.splitSelected(sourceSpace: pickup.space, picks: pickup.picks, stacked: stacked)
    }) { [weak self] first in
      guard let self, side.spaceId == pickup.space, selected == active else { return }
      select(pickup.picks.contains(where: { $0.id == active }) ? active : first)
    }
  }

  func splitSource(_ row: Row) -> SplitSource? {
    guard !side.locked, !row.folder else { return nil }
    var revision: String?
    if row.split {
      // The row can belong to a split that is not on screen.
      guard
        let shown = layout?.gridId == row.gridId ? layout : session.layout(tab: row.id),
        shown.gridId == row.gridId
      else { return nil }
      revision = shown.revision
    }
    return SplitSource(space: side.spaceId, tab: row.pick, revision: revision)
  }

  func openSplit(_ row: Row) {
    guard let source = splitSource(row) else {
      message = "This tab or split changed. Try again."
      refresh()
      return
    }
    sheet = .split(source)
  }

  func split(_ source: SplitSource, with partner: TabPick, stacked: Bool) {
    sheet = nil
    let active = selected
    write({ core in
      try core.splitAt(
        sourceSpace: source.space, picks: [partner], target: source.tab, expected: source.revision,
        edge: stacked ? .bottom : .right)
    }) { [weak self] _ in
      guard let self, side.spaceId == source.space, selected == active, sheet == nil else { return }
      select(source.tab.id)
    }
  }

  func swapPane(_ split: Layout, tab: String) {
    write { core in
      try core.swapPane(grid: split.gridId, expected: split.revision, tab: tab)
    }
  }

  func removeSplit(_ split: Layout, only tab: String? = nil) {
    write { core in
      if let tab {
        try core.detachPane(grid: split.gridId, expected: split.revision, tab: tab)
      } else {
        try core.removeSplit(grid: split.gridId, expected: split.revision)
      }
    }
  }

  func splitDestination(_ source: TabPickup, on id: String) -> TabPick? {
    guard !source.folder, !side.locked, preview == nil, sheet == nil, panes.contains(id),
      source.current(in: side), source.revision == layout?.revision,
      let target = side.rows.first(where: { $0.id == id && !$0.folder })
    else { return nil }
    let additions = Set(source.tabs.map(\.id)).subtracting([id])
    guard !additions.isEmpty,
      side.rows.filter({ additions.contains($0.id) && !$0.folder && (!$0.split || $0.gridId == target.gridId) }).count
        == additions.count
    else { return nil }
    return target.pick
  }

  func dock(_ source: TabPickup, on target: TabPick, edge: SplitEdge) {
    guard splitDestination(source, on: target.id) == target,
      let newTab = source.tabs.first(where: { $0.id != target.id })?.id
    else { return }
    let active = selected
    write({ core in
      try core.splitAt(
        sourceSpace: source.space, picks: source.tabs, target: target, expected: source.revision,
        edge: edge)
    }) { [weak self] _ in
      guard let self, side.spaceId == source.space, selected == active else { return }
      let projected = session.layout(tab: target.id)?.project(target.id, wide: wide)
      select(projected?.contains(newTab) == true ? target.id : newTab)
    }
  }

  func createFolder(_ name: String, under parent: String, picks: [TabPick] = []) {
    let space = side.spaceId
    write({ core in
      try core.folderWithTabs(space: space, parent: parent, title: name, picks: picks)
    }) { [weak self] _ in
      guard let self, side.spaceId == space else { return }
      var remaining = Set<String>()
      var next: String? = parent
      while let id = next, !id.isEmpty, remaining.insert(id).inserted {
        next = side.item(id)?.parentId
      }
      resetSelection()
      folded.subtract(remaining)
    }
  }

  // Menu moves keep the marked tabs and folded folders.
  func move(_ pickup: TabPickup, _ placement: DropTarget, _ anchor: String = "") {
    sheet = nil
    write { core in try pickup.place(in: core, placement, anchor) }
  }

  func move(_ pickup: TabPickup, to folder: Row, in space: String) {
    sheet = nil
    write { core in
      try core.placeSeenInFolder(
        source: pickup.pick, sourceSpace: pickup.space, destinationSpace: space, folder: folder.pick)
    }
  }

  func place(_ pickup: TabPickup, _ placement: DropTarget, _ anchor: String) {
    guard pickup.current(in: side), !pickup.excludes(in: side).contains(anchor),
      side.item(anchor) != nil
    else { return }
    sheet = nil
    var reveal = Set<String>()
    var parent = placement == .inside ? anchor : side.item(anchor)?.parentId
    while let id = parent, !id.isEmpty, reveal.insert(id).inserted {
      parent = side.item(id)?.parentId
    }
    write({ core in
      if pickup.picks.count < 2 {
        try pickup.place(in: core, placement, anchor)
      } else {
        try core.placeTabs(
          sourceSpace: pickup.space, picks: pickup.picks, placement: placement, anchor: anchor)
      }
    }) { [weak self] in
      guard let self, side.spaceId == pickup.space else { return }
      resetSelection()
      folded.subtract(reveal)
    }
  }
}

struct SidebarLine: Identifiable {
  let row: Row
  let map: SplitMap?
  var last: Row? = nil
  var id: String { row.id }

  func destination(
    for pickup: TabPickup, tile: Bool, rtl: Bool, at point: CGPoint, size: CGSize
  ) -> (placement: DropTarget, anchor: String)? {
    let anchor = point.y >= size.height / 2 ? last ?? row : row
    guard let placement = pickup.target(on: anchor, tile: tile, rtl: rtl, at: point, size: size)
    else { return nil }
    return (placement, anchor.id)
  }
}

extension Row {
  var sidebarIndent: CGFloat { 13 * CGFloat(min(depth, 5)) }
}

extension Sidebar {
  func lines(folded: Set<String>, width: CGFloat, layout: (String) -> Layout?) -> [SidebarLine] {
    let shown = visible(folded)
    var groups = Dictionary(grouping: shown.filter(\.split), by: \.gridId)
    var mapped = Set<String>()
    return shown.enumerated().compactMap { index, row in
      guard row.split else { return SidebarLine(row: row, map: nil) }
      if mapped.contains(row.gridId) { return nil }
      if let members = groups.removeValue(forKey: row.gridId), members.count > 1,
        let grid = layout(row.id),
        let map = SplitMap(members, grid: grid, width: width - row.sidebarIndent)
      {
        mapped.insert(row.gridId)
        // The map follows pane order, but a drop belongs in sidebar order.
        // Stop at the first gap so it stays above the next unrelated row.
        let run = shown[index...].prefix { $0.gridId == row.gridId }
        return SidebarLine(row: row, map: map, last: run.last)
      }
      return SidebarLine(row: row, map: nil)
    }
  }
}

struct SplitMap {
  struct Cell: Identifiable {
    let row: Row
    let frame: CGRect
    var id: String { row.id }
  }

  let cells: [Cell]
  let height: CGFloat

  init?(_ rows: [Row], grid: Layout, width: CGFloat) {
    // The core can advance between the sidebar snapshot and the layout read.
    // Keep individual rows for partial, cross-folder or out-of-date groups.
    guard let first = rows.first, rows.count == grid.panes.count,
      rows.allSatisfy({
        $0.gridId == grid.gridId && $0.parentId == first.parentId && $0.recovered == first.recovered
      })
    else { return nil }
    let members = rows.sorted { $0.paneIndex < $1.paneIndex }
    guard members.elementsEqual(grid.panes, by: { $0.id == $1.tab }) else { return nil }

    let x = Cuts(grid.panes.flatMap { [$0.left, $0.left + $0.width] }, length: width)
    let y = Cuts(grid.panes.flatMap { [$0.top, $0.top + $0.height] })
    var result = [Cell]()
    for (row, pane) in zip(members, grid.panes) {
      let left = x.at(pane.left)
      let top = y.at(pane.top)
      let frame = CGRect(
        x: left, y: top, width: x.at(pane.left + pane.width) - left,
        height: y.at(pane.top + pane.height) - top)
      guard frame.width >= 44, frame.height >= 44 else { return nil }
      result.append(Cell(row: row, frame: frame))
    }
    cells = result
    height = y.length
  }

  // Move shared edges together to preserve the shape of nested splits while
  // reserving a tappable area for each pane. Merge Float rounding differences.
  private struct Cuts {
    let length: CGFloat
    let edges: [(Float, CGFloat)]

    init(_ values: [Float], length: CGFloat? = nil) {
      var stops = [Float]()
      for value in values.sorted() {
        if let last = stops.last, value - last < 0.00001 { continue }
        stops.append(value)
      }
      let count = CGFloat(stops.count - 1)
      let extent = length ?? count * 52
      let step = min(44, (extent / count).rounded(.down))
      var previous = -step
      edges = stops.enumerated().map { index, value in
        let limit = extent - (count - CGFloat(index)) * step
        previous = max(previous + step, min(limit, (CGFloat(value) * extent).rounded()))
        return (value, previous)
      }
      self.length = extent
    }

    func at(_ value: Float) -> CGFloat {
      edges.first { abs($0.0 - value) < 0.00001 }!.1
    }
  }
}
