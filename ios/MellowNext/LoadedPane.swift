// Live web views have device-local lifetimes. A remote close or navigation
// may detach one from the shared layout while its form is still being edited.
struct LoadedPane: Identifiable, Equatable {
  var row: Row
  var localCopy = false
  var id: String { row.id }
  var title: String { localCopy ? "Local copy" : row.title }
}

extension Array where Element == LoadedPane {
  var isSharedSplit: Bool {
    count == 2 && !contains(where: { $0.localCopy }) && !self[0].row.gridId.isEmpty
      && self[0].row.gridId == self[1].row.gridId
  }

  func reconcile(_ rows: [Row], edited: (String) -> Bool) -> [LoadedPane] {
    let live = compactMap { pane -> LoadedPane? in
      if pane.localCopy { return pane }
      if let row = rows.first(where: { $0.id == pane.id }),
        row.navigationId == pane.row.navigationId
      {
        return LoadedPane(row: row)
      }
      return edited(pane.id) ? LoadedPane(row: pane.row, localCopy: true) : nil
    }
    return live.isSharedSplit ? live.sorted { $0.row.paneIndex < $1.row.paneIndex } : live
  }
}
