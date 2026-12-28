import AVFoundation
import UIKit
import WebKit

extension CaptureInput {
  var authorized: Bool {
    (!includes(.camera) || AVCaptureDevice.authorizationStatus(for: .video) == .authorized)
      && (!includes(.microphone) || AVCaptureDevice.authorizationStatus(for: .audio) == .authorized)
  }
}

// A missing UI delegate falls back to WebKit's own site prompt. Never use
// that fallback for a test page or a detached view.
@MainActor
final class BlockCapture: NSObject, WKUIDelegate {
  static let shared = BlockCapture()
  func webView(
    _ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
    initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
    decisionHandler: @escaping @MainActor @Sendable (WKPermissionDecision) -> Void
  ) {
    decisionHandler(.deny)
  }
}

@MainActor
private final class CaptureShutdown {
  private var pending = 2
  private let finished: @MainActor () -> Void
  init(_ finished: @escaping @MainActor () -> Void) { self.finished = finished }
  func complete() {
    pending -= 1
    if pending == 0 { finished() }
  }
}

@MainActor
final class WebCapture: NSObject, UIGestureRecognizerDelegate {
  private weak var browser: Browsing?
  private weak var page: BrowserPage?
  private weak var view: WKWebView?
  private let tap = UITapGestureRecognizer(target: nil, action: nil)
  private var observers: [NSKeyValueObservation] = []
  private var visible = false

  init(_ view: WKWebView, page: BrowserPage, in browser: Browsing) {
    self.browser = browser
    self.page = page
    self.view = view
    super.init()
    tap.cancelsTouchesInView = false
    tap.delaysTouchesEnded = false
    tap.delegate = self
    view.addGestureRecognizer(tap)
    observers = [
      view.observe(\.cameraCaptureState, options: [.new]) { [weak self] _, _ in
        Task { @MainActor in self?.changed() }
      },
      view.observe(\.microphoneCaptureState, options: [.new]) { [weak self] _, _ in
        Task { @MainActor in self?.changed() }
      },
      view.observe(\.fullscreenState, options: [.new]) { [weak self] _, _ in
        Task { @MainActor in self?.changed() }
      },
    ]
  }

  private var foreground: Bool {
    guard visible, let view, !view.isHidden, view.fullscreenState == .notInFullscreen,
      view.window?.windowScene?.activationState == .foregroundActive,
      UIApplication.shared.applicationState == .active
    else { return false }
    return true
  }

  // Observe a physical touch without recognizing a gesture, delaying it or
  // installing a handler in the web document.
  func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch)
    -> Bool
  {
    if gestureRecognizer === tap, foreground, let page, let browser {
      browser.capture.touched(page, in: browser)
    }
    return false
  }

  func show(_ visible: Bool) {
    self.visible = visible
    if !visible { leave() }
  }

  func leave() {
    if let page { browser?.capture.leave(page) }
  }

  func detach() {
    if let page { browser?.capture.closed(page) }
    observers.removeAll()
    view?.removeGestureRecognizer(tap)
    tap.delegate = nil
    view = nil
    page = nil
    browser = nil
  }

  private func stop(_ finished: @escaping @MainActor () -> Void) {
    guard let view else {
      finished()
      return
    }
    let barrier = CaptureShutdown(finished)
    // WebKit's .none ends the tracks and resets user media access for
    // this page. Muting or pausing playback would leave permission alive.
    view.setCameraCaptureState(.none) { barrier.complete() }
    view.setMicrophoneCaptureState(.none) { barrier.complete() }
  }

  private func changed() {
    guard let view, let page, let browser else { return }
    let recording = CaptureInput.requested(
      camera: view.cameraCaptureState != .none, microphone: view.microphoneCaptureState != .none)
    guard let grant = browser.capture.grant, grant.page.owner == page.key else {
      if recording != nil { stop {} }
      if !foreground { leave() }
      return
    }
    guard !grant.stopping else { return }
    guard foreground, browser.active === page, page.captureDocument == grant.page.document,
      page.activeOrigin == grant.page.origin, grant.devices.authorized,
      recording.map(grant.devices.includes) ?? true
    else {
      browser.capture.stop(grant)
      return
    }
    if recording == nil && grant.recording != nil {
      browser.capture.stop(grant)
    } else {
      grant.recording = recording
    }
  }

  func request(
    in sender: WKWebView, for origin: WKSecurityOrigin, frame: WKFrameInfo,
    type: WKMediaCaptureType,
    decide: @escaping @MainActor @Sendable (WKPermissionDecision) -> Void
  ) {
    let devices: CaptureInput
    switch type {
    case .camera: devices = .camera
    case .microphone: devices = .microphone
    case .cameraAndMicrophone: devices = .both
    @unknown default:
      decide(.deny)
      return
    }
    let principal = frame.securityOrigin
    guard sender === view, frame.webView === sender, frame.isMainFrame,
      let page, let browser, let address = sender.url,
      webAddress(url: address.absoluteString)?.url == page.url,
      let source = SiteQuestion.source(
        scheme: origin.`protocol`, host: origin.host, port: origin.port),
      let initiating = SiteQuestion.source(
        scheme: principal.`protocol`, host: principal.host, port: principal.port)
    else {
      decide(.deny)
      return
    }
    browser.capture.request(
      in: browser, from: page, origin: source, frame: initiating, devices: devices,
      ready: { [weak self] in
        guard let self, foreground, view?.url == address, view?.isLoading == false else {
          return false
        }
        return devices.authorized
      },
      shutdown: { [weak self] finished in
        if let self { stop(finished) } else { finished() }
      },
      reply: { allow in decide(allow ? .grant : .deny) })
  }
}
