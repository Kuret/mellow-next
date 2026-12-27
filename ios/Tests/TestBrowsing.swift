import Foundation

@MainActor
func exerciseBrowser() async throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: directory) }
  let session = try Session.open(directory: directory.path, profile: nil)
  let browser = Browsing(session: session)
  let home = browser.side.spaceId

  let tracker = try NSRegularExpression(pattern: WebRules.pattern(for: "doubleclick.net"))
  for url in [
    "https://ads.doubleclick.net/banner", "http://foo.bar.doubleclick.net.:8080/track",
    "https://doubleclick.net/", "https://example.test/doubleclick.net/",
    "https://doubleclick.net.example/", "https://notdoubleclick.net/",
    "https://doubleclick.net@example.com/",
  ] {
    let matched = tracker.firstMatch(in: url, range: NSRange(url.startIndex..., in: url)) != nil
    precondition(matched == blockedRequest(url: url))
  }
  let rules = try WebRules.encoded(filterDomains())
  let encoded = try JSONSerialization.jsonObject(with: Data(rules.utf8)) as! [[String: Any]]
  precondition(encoded.count == filterDomains().count && encoded.count > 5000)

  var policy = WebNavigation()
  precondition(!policy.request(url: "about:blank", method: "GET", hasBody: false))
  precondition(policy.request(url: "https://site.test", method: "GET", hasBody: false))
  precondition(policy.response(url: "https://site.test/next"))
  precondition(policy.commit(url: "https://site.test/next#section"))
  precondition(!policy.commit(url: "https://site.test/next"))
  precondition(policy.request(url: "https://site.test", method: "POST", hasBody: true))
  precondition(policy.response(url: "https://site.test/form"))
  precondition(!policy.commit(url: "https://site.test/form"))
  precondition(policy.request(url: "https://site.test", method: "GET", hasBody: false))
  precondition(!policy.commit(url: "https://unrelated.test/"))

  let remote = try session.openUrl(space: home, url: "https://first.example/test")
  browser.refresh()
  precondition(browser.pages.isEmpty && browser.selected.isEmpty)
  browser.select(remote.id)
  let original = browser.active!
  browser.commit(original, url: remote.url, share: true)
  browser.finished(original, title: "Reference", success: true)
  await browser.drain()
  precondition(browser.row?.title == "Reference")
  precondition(session.recent().first?.url == remote.url)
  browser.commit(original, url: "https://first.example/form", share: false)
  browser.finished(original, title: "Form results", success: true)
  await browser.drain()
  precondition(browser.row?.url == remote.url && browser.row?.title == "Reference")
  original.input()
  _ = try session.navigate(
    tab: remote.id, expected: remote.navigationId, url: "https://first.example/other")
  browser.refresh()
  precondition(browser.active === original && original.local)
  precondition(browser.recovered.count == 1)
  browser.close(browser.selected)
  precondition(browser.sheet == .close(browser.selected))
  browser.close(browser.selected, confirmed: true)
  precondition(original.closed)

  browser.submit("two.example")
  await browser.drain()
  let other = browser.selected
  precondition(browser.active?.url == "https://two.example/")
  try session.splitTabs(first: remote.id, second: other, stacked: true)
  browser.wide = true
  browser.refresh()
  precondition(browser.panes == [remote.id, other])
  precondition(browser.pages[remote.id] == nil)
  browser.select(remote.id)
  await browser.drain()
  precondition(browser.panes.allSatisfy { browser.pages[$0] != nil })
  browser.wide = false
  precondition(browser.panes == [remote.id])
  let page = browser.active!
  try session.closeTab(tab: remote.id)
  browser.refresh()
  precondition(page.closed && browser.selected == "" && browser.layout == nil)
  browser.restore()
  await browser.drain()
  precondition(browser.selected != remote.id && !browser.selected.isEmpty)

  browser.newSpace("Reading")
  await browser.drain()
  let reading = browser.side.spaceId
  precondition(reading != home)
  browser.edit(.newFolder, reading, "Weekend")
  await browser.drain()
  let target = browser.side.rows.first!.id
  browser.incoming("file:///example")
  precondition(browser.preview == nil)
  browser.incoming("https://private.example")
  let preview = browser.preview!
  browser.commit(preview, url: "https://private.example/a", share: true)
  browser.finished(preview, title: "Private", success: true)
  browser.dismissPreview()
  precondition(preview.closed && browser.offered == nil)
  precondition(session.findTabs(space: reading, query: "private", limit: 5).isEmpty)
  precondition(!session.recent().contains { $0.host == "private.example" })
  browser.incoming("https://kept.example")
  browser.commit(browser.preview!, url: "https://kept.example/redirect", share: true)
  browser.dismissPreview(keep: true)
  precondition(browser.sheet == .keep)
  browser.keep(space: reading, folder: target)
  await browser.drain()
  precondition(
    browser.row?.parentId == target && browser.row?.url == "https://kept.example/redirect")
  precondition(browser.side.visible([target]).count == 1)
  browser.settings { $0.appearance = "Dusk" }
  browser.hide()
  await browser.drain()
  precondition(browser.pages.isEmpty && browser.side.locked)
  browser.resume()
  await browser.drain()
  precondition(!browser.side.locked && session.preferences().appearance == "Dusk")
  browser.dispose()
  print("Swift browser state checks passed")
}
