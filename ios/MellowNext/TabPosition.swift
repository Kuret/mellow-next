import Foundation

/// Only the opaque, one-use token is handed to the system drag session.
/// All tab data stays inside this Space until the move commits.
struct TabPickup: Equatable, Sendable {
  let source: String
  let originalPosition: String
  let space: String
  let folder: Bool
  let token = UUID()

  init(_ row: Row, in space: String) {
    source = row.id
    originalPosition = row.positionId
    self.space = space
    folder = row.folder
  }

  func current(in side: Sidebar) -> Bool {
    !side.locked && space == side.spaceId && side.item(source)?.positionId == originalPosition
  }

  func excludes(in side: Sidebar) -> Set<String> {
    var excluded: Set<String> = [source]
    guard folder, let index = side.rows.firstIndex(where: { $0.id == source }) else {
      return excluded
    }
    let depth = side.rows[index].depth
    for row in side.rows[(index + 1)...] {
      if row.depth <= depth { break }
      excluded.insert(row.id)
    }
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
    guard row.id != source, size.height > 0, size.width > 0 else { return nil }
    if tile {
      if folder { return nil }
      return ((point.x < size.width / 2) != rtl) ? .before : .after
    }
    let fraction = point.y / size.height
    if row.folder && (0.22...0.78).contains(fraction) { return .inside }
    return fraction < 0.5 ? .before : .after
  }
}

struct TabDragSession {
  private(set) var pickup: TabPickup?

  mutating func begin(_ row: Row, in space: String) -> Data {
    let source = TabPickup(row, in: space)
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

extension Browsing {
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
      folded.subtract(remaining)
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
      try core.placeRow(
        item: pickup.source, positionId: pickup.originalPosition, sourceSpace: pickup.space,
        placement: placement, anchor: anchor)
    }) { [weak self] in self?.folded.subtract(reveal) }
  }
}
