import XCTest

/// The SiteCheck scheme installs a separate app. Its automated checks have
/// their own receipt, even when a manual restart check is pending.
final class SiteChecks: XCTestCase {
  @MainActor
  func testWebKitAcrossRelaunch() async throws {
    continueAfterFailure = false
    let app = XCUIApplication()
    app.launchEnvironment["MELLOW_SITE_CHECK_RUN"] = "start"
    app.launch()

    func has(_ id: String) -> Bool {
      app.descendants(matching: .any).matching(identifier: "site-check.\(id)").firstMatch.exists
    }

    func finish(_ action: String, visits: Int, timeout: TimeInterval) -> Bool {
      let expected = "site-check.result.\(action)"
      let done = app.descendants(matching: .any).matching(
        NSPredicate(format: "identifier == %@ OR identifier == %@", expected, "site-check.failure")
      ).firstMatch
      guard done.waitForExistence(timeout: timeout), done.identifier == expected,
        has("visits.\(visits)-of-\(visits)")
      else {
        XCTFail("\(expected)\n\(app.debugDescription)")
        return false
      }
      // The icon and content checks report their own failures. A failure
      // here must not prevent collecting the restart result.
      continueAfterFailure = true
      XCTAssertTrue(has("icons.\(visits)-of-\(visits)"), app.debugDescription)
      continueAfterFailure = false
      return true
    }

    func tap(_ title: String) {
      let button = app.buttons[title]
      XCTAssertTrue(button.waitForExistence(timeout: 30), app.debugDescription)
      button.tap()
    }

    guard finish("regular", visits: 20, timeout: 960) else { return }
    continueAfterFailure = true
    XCTAssertTrue(has("form.passed"), app.debugDescription)
    XCTAssertTrue(has("page.Blocked"), app.debugDescription)
    // An unavailable worker is a separate outcome, never proof of blocking.
    if has("worker.Unavailable") {
      let note = XCTAttachment(string: "Service worker requests · Unavailable")
      note.lifetime = .keepAlways
      add(note)
    } else {
      XCTAssertTrue(has("worker.Blocked"), app.debugDescription)
    }
    continueAfterFailure = false

    tap("Save test data")
    guard finish("save", visits: 5, timeout: 240) else { return }
    XCUIDevice.shared.press(.home)
    // A busy Simulator can take several seconds to switch apps or suspend
    // the app before the test runner observes the background transition.
    let deadline = ContinuousClock.now.advanced(by: .seconds(30))
    var state = app.state
    while state != .runningBackground && state != .runningBackgroundSuspended {
      guard state != .notRunning, ContinuousClock.now < deadline else {
        XCTFail("Mellow Checks didn’t enter the background or suspend (state \(state.rawValue)).")
        return
      }
      try await Task.sleep(for: .milliseconds(100))
      state = app.state
    }
    // Let WebKit flush persistent site data after the scene goes inactive.
    try await Task.sleep(for: .seconds(3))
    app.terminate()
    XCTAssertTrue(app.wait(for: .notRunning, timeout: 10))

    app.launchEnvironment["MELLOW_SITE_CHECK_RUN"] = "reopen"
    app.launch()
    tap("Check saved data")
    _ = finish("verify", visits: 5, timeout: 420)
  }
}
