import XCTest

/// Drives the browser window of Mellow Checks with a temporary profile. Its
/// two tabs load pages from the app itself, so nothing leaves the Simulator.
final class BrowserChecks: XCTestCase {
  @MainActor
  func testSidebarEditorAndSplit() throws {
    #if !targetEnvironment(simulator)
      throw XCTSkip("Run this check in iOS Simulator.")
    #else
      continueAfterFailure = false
      let app = XCUIApplication()
      app.launchEnvironment["MELLOW_BROWSER_CHECK"] = "1"
      app.launch()

      let newTab = app.buttons["sidebar.new-tab"]
      let address = app.buttons["Address and search"]
      let firstPage = app.webViews.staticTexts["Engine check"]
      let secondPage = app.webViews.buttons["Tap"]

      func row(_ title: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label CONTAINS %@", title)).firstMatch
      }

      func see(_ element: XCUIElement, timeout: TimeInterval = 30) {
        XCTAssertTrue(element.waitForExistence(timeout: timeout), app.debugDescription)
      }

      func expect(_ format: String, _ object: Any) {
        let done = XCTNSPredicateExpectation(
          predicate: NSPredicate(format: format), object: object)
        XCTAssertEqual(XCTWaiter.wait(for: [done], timeout: 30), .completed, app.debugDescription)
      }

      // A phone hides the sidebar after a choice. A wide iPad keeps it docked.
      func showSidebar() {
        if newTab.waitForExistence(timeout: 3), newTab.isHittable { return }
        see(app.buttons["Show sidebar"])
        app.buttons["Show sidebar"].tap()
        see(newTab)
      }

      func openEditor() -> XCUIElement {
        showSidebar()
        newTab.tap()
        see(app.navigationBars["New tab"])
        let field = app.textFields["Search or enter an address"]
        see(field)
        field.tap()
        // A new Simulator can cover the keys with an introduction.
        for label in ["Continue", "Not Now"] {
          let tip = app.buttons[label]
          if tip.waitForExistence(timeout: 1) { tip.tap() }
        }
        return field
      }

      // An empty SwiftUI field reports its placeholder as the value.
      func isEmpty(_ field: XCUIElement) -> Bool {
        let value = field.value as? String ?? ""
        return value.isEmpty || value == field.placeholderValue
      }

      func any(_ labels: [String]) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label IN %@", labels as NSArray))
          .firstMatch
      }

      // Both seeded tabs are listed and neither is open.
      // Avoid snapshotting the whole app while the Simulator is starting.
      let sidebar = app.buttons.matching(
        NSPredicate(format: "identifier == %@ OR label == %@", "sidebar.new-tab", "Show sidebar")
      ).firstMatch
      see(sidebar, timeout: 60)
      showSidebar()
      see(row("Fixture one"), timeout: 30)
      see(row("Fixture two"))
      XCTAssertFalse(row("Fixture one").isSelected)
      XCTAssertFalse(row("Fixture two").isSelected)

      // This plain fixture cannot persist device settings or offer setup help.
      app.buttons["Menu"].tap()
      see(app.buttons["Settings"])
      app.buttons["Settings"].tap()
      see(app.navigationBars["Settings"])
      let unavailable = app.staticTexts["AutoFill tips are unavailable."]
      let system = app.staticTexts["passwords.system"]
      for _ in 0..<4 where !system.exists { app.swipeUp() }
      see(unavailable)
      see(system)
      XCTAssertTrue(system.label.contains("may still suggest passwords"))
      XCTAssertFalse(app.switches["Show AutoFill tips on this device"].exists)
      XCTAssertFalse(app.staticTexts["passwords.setup"].exists)
      app.navigationBars["Settings"].buttons["Done"].tap()
      expect("exists == false", app.navigationBars["Settings"])

      // The New tab editor takes text, clears it and closes without a change.
      let field = openEditor()
      XCTAssertTrue(isEmpty(field), app.debugDescription)
      field.typeText("127.0.0.1")
      XCTAssertEqual(field.value as? String, "127.0.0.1")
      see(app.buttons["Go to 127.0.0.1"])
      app.buttons["Clear"].tap()
      expect("exists == false", app.buttons["Clear"])
      XCTAssertTrue(isEmpty(field), app.debugDescription)
      app.navigationBars["New tab"].buttons["Done"].tap()
      expect("exists == false", app.navigationBars["New tab"])

      // Selecting a tab loads its page and shows its host.
      showSidebar()
      row("Fixture one").tap()
      // WebKit may have to compile the rule list before its first request.
      see(firstPage, timeout: 180)
      showSidebar()
      XCTAssertTrue(row("Fixture one").isSelected)
      XCTAssertFalse(row("Fixture two").isSelected)
      let shown = address.value as? String ?? ""
      XCTAssertTrue(
        shown.hasPrefix("HTTP 127.0.0.1:")
          && UInt16(shown.dropFirst("HTTP 127.0.0.1:".count)) != nil,
        "\(shown)\n\(app.debugDescription)")

      // The command list splits the selected tab with the other one.
      _ = openEditor()
      let commands = app.collectionViews.buttons["Commands"]
      see(commands)
      commands.tap()
      let command = app.collectionViews.buttons["Split with"]
      see(command)
      command.tap()
      see(app.navigationBars["Split with"])
      see(app.buttons["Side by side"])
      see(app.buttons["Stacked"])
      // The sidebar behind the sheet also lists both fixture titles.
      let choices = app.collectionViews.containing(
        NSPredicate(format: "label == %@", "Side by side")
      ).firstMatch
      see(choices)
      let partner = choices.buttons.matching(
        NSPredicate(format: "label CONTAINS %@", "Fixture two")
      ).firstMatch
      see(partner)
      XCTAssertFalse(
        choices.buttons.matching(
          NSPredicate(format: "label CONTAINS %@", "Fixture one")
        ).firstMatch.exists)
      partner.tap()
      expect("exists == false", app.navigationBars["Split with"])

      // A wide window shows both pages. A narrow one offers the other pane.
      let choose = any(["Choose a pane"])
      see(any(["Resize split", "Choose a pane"]))
      if choose.exists {
        choose.tap()
        // The menu buttons are direct children of their cells. The sidebar
        // rows in the scroll view behind the menu have the same labels.
        let panes = app.cells.children(matching: .button)
        see(panes["Fixture one"])
        let other = panes["Fixture two"]
        see(other)
        other.tap()
        see(secondPage, timeout: 60)
        showSidebar()
        XCTAssertTrue(row("Fixture two").isSelected)
        XCTAssertFalse(row("Fixture one").isSelected)
      } else {
        see(firstPage, timeout: 60)
        see(secondPage, timeout: 60)
        expect("count >= 2", app.webViews)
      }
    #endif
  }
}
