import Foundation
import Observation

enum CaptureInput: CaseIterable, Sendable {
  case camera, microphone, both
  func includes(_ input: Self) -> Bool { self == .both || self == input }
  static func requested(camera: Bool, microphone: Bool) -> Self? {
    if camera { return microphone ? .both : .camera }
    return microphone ? .microphone : nil
  }
}

// A reload can leave the URL and the native view unchanged. The document
// ID changes on every main-frame commit. Nothing here is shared or saved.
struct CapturePage: Equatable {
  let owner: UUID
  let document: UUID
  let address: String
  let origin: String

  @MainActor init?(_ page: BrowserPage, in browser: Browsing) {
    guard !browser.separate, browser.fullScreenPage == nil, browser.active === page, page.canReopen,
      !page.preview, !page.local, !browser.side.locked,
      browser.access?.current === browser, browser.access?.prompt == nil,
      browser.preview == nil, browser.download == nil, browser.upload == nil,
      browser.question == nil, browser.message == nil,
      let source = page.activeOrigin, source.hasPrefix("https://"), source.utf8.count <= 120
    else { return nil }
    owner = page.key
    document = page.captureDocument
    address = page.url
    origin = source
  }

  @MainActor func current(in browser: Browsing) -> Bool {
    guard let page = browser.active, browser.canAsk(page) else { return false }
    return self == CapturePage(page, in: browser)
  }
}

@MainActor
final class CaptureReview: Identifiable {
  let id = UUID()
  let page: CapturePage
  let devices: CaptureInput
  let until: ContinuousClock.Instant
  fileprivate var touch: ContinuousClock.Instant?

  fileprivate init(_ page: CapturePage, devices: CaptureInput, now: ContinuousClock.Instant) {
    self.page = page
    self.devices = devices
    until = now + .seconds(60)
  }
}

@MainActor @Observable
final class CaptureGrant: Identifiable {
  typealias Shutdown = @MainActor (@escaping @MainActor () -> Void) -> Void
  let id = UUID()
  let page: CapturePage
  let devices: CaptureInput
  fileprivate let shutdown: Shutdown
  fileprivate(set) var stopping = false
  var recording: CaptureInput?

  fileprivate init(_ page: CapturePage, devices: CaptureInput, shutdown: @escaping Shutdown) {
    self.page = page
    self.devices = devices
    self.shutdown = shutdown
  }
}

@MainActor
final class CapturePrompt: Identifiable {
  let id = UUID()
  let candidate: CaptureGrant
  let until: ContinuousClock.Instant
  fileprivate let ready: @MainActor () -> Bool
  private var handler: (@MainActor (Bool) -> Void)?

  fileprivate init(
    _ candidate: CaptureGrant, now: ContinuousClock.Instant,
    ready: @escaping @MainActor () -> Bool,
    reply: @escaping @MainActor (Bool) -> Void
  ) {
    self.candidate = candidate
    until = now + .seconds(30)
    self.ready = ready
    handler = reply
  }

  fileprivate func finish(_ granted: Bool) {
    let reply = handler
    handler = nil
    reply?(granted)
  }
}

@MainActor @Observable
final class SiteCapture {
  private(set) var review: CaptureReview?
  private(set) var prompt: CapturePrompt?
  private(set) var grant: CaptureGrant?
  var busy: Bool { review != nil || prompt != nil || grant != nil }

  @discardableResult
  func listen(
    in browser: Browsing, for page: CapturePage, devices: CaptureInput,
    now: ContinuousClock.Instant = .now
  ) -> Bool {
    guard !busy, browser.sheet == .protections, let active = browser.active,
      page == CapturePage(active, in: browser)
    else { return false }
    browser.reveal = false
    browser.sheet = nil
    guard page.current(in: browser) else { return false }
    review = CaptureReview(page, devices: devices, now: now)
    return true
  }

  func touched(_ page: BrowserPage, in browser: Browsing, now: ContinuousClock.Instant = .now) {
    guard let review, review.page.owner == page.key, now < review.until,
      review.page.current(in: browser)
    else { return }
    review.touch = now
  }

  func request(
    in browser: Browsing, from page: BrowserPage, origin: String, frame: String,
    devices: CaptureInput, now: ContinuousClock.Instant = .now,
    ready: @escaping @MainActor () -> Bool,
    shutdown: @escaping CaptureGrant.Shutdown,
    reply: @escaping @MainActor (Bool) -> Void
  ) {
    guard let check = review, check.page.owner == page.key,
      check.page.current(in: browser), check.page.origin == siteOrigin(page: origin),
      check.page.origin == siteOrigin(page: frame), check.devices.includes(devices),
      now < check.until, let tap = check.touch, tap <= now, now < tap + .seconds(3),
      ready()
    else {
      reply(false)
      return
    }
    review = nil
    browser.offeredLink = nil
    let grant = CaptureGrant(check.page, devices: devices, shutdown: shutdown)
    prompt = CapturePrompt(grant, now: now, ready: ready, reply: reply)
  }

  func answer(
    _ question: CapturePrompt, in browser: Browsing, approve: Bool,
    now: ContinuousClock.Instant = .now
  ) {
    guard prompt === question else { return }
    prompt = nil
    let candidate = question.candidate
    let allow =
      approve && now < question.until && candidate.page.current(in: browser)
      && question.ready()
    if allow { grant = candidate }
    question.finish(allow)
  }

  func dismiss(_ check: CaptureReview) {
    if review === check { review = nil }
  }

  func cancel(from page: BrowserPage? = nil) {
    if page == nil || review?.page.owner == page?.key { review = nil }
    guard let current = prompt, page == nil || current.candidate.page.owner == page?.key
    else { return }
    prompt = nil
    current.finish(false)
  }

  // Keep the indicator until WebKit confirms both device stops. A delayed
  // callback cannot clear the indicator for a later permission.
  func stop(_ current: CaptureGrant) {
    guard grant === current, !current.stopping else { return }
    current.stopping = true
    current.shutdown { [weak self, weak current] in
      if let self, let current, grant === current { grant = nil }
    }
  }

  func leave(_ page: BrowserPage? = nil) {
    cancel(from: page)
    if let grant, page == nil || grant.page.owner == page?.key { stop(grant) }
  }

  func closed(_ page: BrowserPage) {
    leave(page)
    if grant?.page.owner == page.key { grant = nil }
  }
}
