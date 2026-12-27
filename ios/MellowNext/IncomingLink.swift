import Foundation
import Observation

/// An incoming address lives only as long as its review sheet. A folder ID
/// is meaningful only in the session that supplied it.
@MainActor @Observable
final class IncomingLink {
  @MainActor
  final class Destination {
    weak var browser: Browsing?
    let space: String
    let name: String

    init(_ browser: Browsing, _ space: String, _ name: String) {
      self.browser = browser
      self.space = space
      self.name = name
    }

    var sidebar: Sidebar? {
      guard let browser, !browser.side.locked else { return nil }
      let view = browser.session.workspace(space: space)
      return !view.locked && view.spaceId == space ? view : nil
    }
  }

  let link: Address
  @ObservationIgnored private weak var source: Browsing?
  private(set) var chosen: Destination?
  private(set) var busy = false
  private(set) var failed = false

  init(_ link: Address, in source: Browsing, protectedLabel: String? = nil) {
    self.link = link
    self.source = source
    if source.protectedSpace {
      chosen = Destination(source, source.side.spaceId, protectedLabel ?? source.side.spaceName)
    }
  }

  private var current: Browsing? {
    guard let source, source.offered === self, source.sheet == .keep, source.preview == nil,
      !source.side.locked
    else { return nil }
    return source
  }

  var directory: Session? {
    guard let source = current, let area = source.linkAccess, area.acceptsLink(from: source)
    else { return nil }
    return area.primary?.session
  }

  func reset() {
    guard !busy, directory != nil else { return }
    failed = false
    chosen = nil
  }

  func ordinary(_ id: String) {
    guard !busy, let main = current?.linkAccess?.primary,
      let space = directory?.sidebar().spaces.first(where: { $0.id == id })
    else { return }
    failed = false
    chosen = Destination(main, space.id, space.name)
  }

  func isolated(_ id: String) async {
    guard !busy, let source = current, let area = source.linkAccess,
      let entry = directory?.isolatedSpaces().first(where: { $0.id == id })
    else { return }
    busy = true
    failed = false
    defer { busy = false }
    if let child = await area.reviewIsolated(id, from: source),
      current === source, !Task.isCancelled
    {
      chosen = Destination(child, child.side.spaceId, entry.label)
    } else {
      failed = true
    }
  }

  func unlock(_ id: String) {
    guard !busy, let source = current, let area = source.linkAccess,
      let entry = directory?.protectedSpaces().first(where: { $0.id == id })
    else { return }
    area.reviewProtected(link, in: entry, from: source)
  }

  func keep(_ place: Destination, folder: String) {
    guard !busy, let source = current, chosen === place,
      let destination = place.browser, let side = place.sidebar,
      folder.isEmpty || side.rows.contains(where: { $0.folder && $0.id == folder })
    else {
      failed = true
      return
    }
    if source.protectedSpace {
      guard destination === source, source.session.protectedActive() else { return }
    } else if source.linkAccess?.activate(destination, from: source) != true {
      failed = true
      return
    }
    source.sheet = nil
    destination.openKeptLink(link.url, space: place.space, folder: folder)
  }
}
