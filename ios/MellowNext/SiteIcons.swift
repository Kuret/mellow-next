import Foundation
import Observation

/// An async reply belongs to this live document, even across a same-URL reload.
/// Clearing history invalidates outstanding reads as well as saved rasters.
struct IconRequest: Equatable, Sendable {
  let tab: String
  let page: UUID
  let document: UUID
  let url: String
  let generation: UUID
}

@MainActor @Observable
final class SiteIcons {
  @ObservationIgnored private var generation = UUID()
  @ObservationIgnored private var restoring: Task<Void, Never>?
  private var saved = [String: SiteIcon]()

  func lookup(_ item: Row) -> SiteIcon? {
    guard !item.folder, let icon = saved[item.id], icon.navigationId == item.navigationId else {
      return nil
    }
    return icon
  }

  func clear() {
    generation = UUID()
    restoring?.cancel()
    restoring = nil
    saved.removeAll()
  }

  // Reading cached pixels must not delay the first sidebar refresh or a
  // remote navigation. Preserve any newer image that arrived during the read.
  func restore(in browser: Browsing, after writes: Task<Void, Never>? = nil) {
    guard !browser.side.locked, browser.prefs.rememberHistory else { return }
    let previous = generation
    restoring?.cancel()
    // Queued or cancelled reads must not keep the protected Space open.
    restoring = Task { [weak self, weak session = browser.session] in
      await writes?.value
      guard !Task.isCancelled else { return }
      let items = await Task.detached(priority: .utility) { [weak session] in
        session?.savedIcons() ?? []
      }.value
      guard let self, !Task.isCancelled, previous == generation else { return }
      for icon in items where saved[icon.tab] == nil && saved.count < 192 { saved[icon.tab] = icon }
      restoring = nil
    }
  }

  func drain() async {
    await restoring?.value
  }

  func request(for page: BrowserPage, in browser: Browsing) -> IconRequest? {
    guard !browser.side.locked, browser.prefs.rememberHistory, !page.local, !page.preview,
      page.canReopen, browser.pages[page.tab] === page, browser.panes.contains(page.tab),
      page.document != nil
    else { return nil }
    return IconRequest(
      tab: page.tab, page: page.key, document: page.captureDocument, url: page.url,
      generation: generation)
  }

  func receive(_ value: String, request sent: IconRequest, in browser: Browsing) {
    guard value.utf8.count == 3072, let page = browser.pages[sent.tab],
      request(for: page, in: browser) == sent, let document = page.document,
      let pixels = Data(base64Encoded: value), pixels.count == 24 * 24 * 4
    else { return }
    browser.write({ session -> SiteIcon? in
      guard let visit = session.currentVisit(tab: sent.tab), visit.url == sent.url,
        document.rememberIcon(
          session: session, url: sent.url, width: 24, height: 24, bgra: pixels)
      else { return nil }
      return SiteIcon(
        tab: sent.tab, navigationId: visit.navigationId, width: 24, height: 24, bgra: pixels)
    }) { [weak self] icon in
      guard let self, let icon, generation == sent.generation else { return }
      if saved.count >= 192, saved[sent.tab] == nil, let old = saved.keys.first {
        saved[old] = nil
      }
      saved[sent.tab] = icon
    }
  }
}
