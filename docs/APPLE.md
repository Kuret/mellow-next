# Test Mellow Next on Apple devices

The personal downloads include a self-contained Xcode project for iPhone and iPad, and a source archive for the Mac. Both use the personal relay. Keep this preview separate from your usual browser. Use test pages and a disposable password. You can try both apps on a Mac without joining the paid Apple Developer Program.

## iPhone or iPad

1. On a Mac, extract `Mellow-Next-iOS.zip`. Keep `Core`, `Resources` and `MellowNext` next to `MellowNext.xcodeproj`.
2. Open that project in Xcode 16.3 or later. Use the iOS 18.4 SDK or newer. Choose the **MellowNext** scheme and an iPhone or iPad Simulator running iOS 17 or newer. Leave the team blank and keep **Automatically manage signing** on. Press **⌘R**. The Simulator needs the full Xcode app and an installed iOS runtime.
3. For a physical [iPhone or iPad](https://developer.apple.com/documentation/xcode/running-your-app-on-simulated-or-physical-devices), select the **MellowNext** target, open **Signing & Capabilities** and choose your team. A [free Apple Account](https://developer.apple.com/help/account/basics/about-your-developer-account/) works for personal testing. Sign in to Xcode and choose your **Personal Team**. The provisioning profile expires after seven days. Rebuild and reinstall the app to keep testing. Use a unique bundle identifier in both the **Debug** and **Release** configurations. Do not add a `.checks` suffix to those identifiers. Select your connected device and press **⌘R**.
4. Start with a local tab. Check the sidebar and open a test page in WebKit. When your relay is ready, choose **Sync → Link this device**.

The Xcode kit includes the Swift bindings and compiled Rust libraries for ARM64 devices and for Apple Silicon and Intel simulators. It has no build scripts and needs no Rust installation. Xcode compiles the interface and signs the app on your Mac.

### Run the Simulator tests

Choose the **MellowSiteChecks** scheme and an iPhone Simulator, then press **⌘U**. This runs the UI tests in the separate **Mellow Checks** app. You don’t need a relay or an Apple signing team. Finish any manual checks on that Simulator before pressing **⌘U**.

One test opens the browser with two local pages, clears an address in **New tab** and splits the selected tab with the other tab. On a narrow screen it switches panes. On a wide screen it checks that both pages are visible. The WebKit test runs 20 visits, saves site data in five Spaces, restarts the app and checks all five again. It checks icons, form privacy and page blocking. An unavailable service worker is recorded separately.

Stay on the **MellowSiteChecks** scheme and press **⌘R** for the [manual checks](#check-site-data-on-iphone-or-ipad). The automated run keeps a separate restart receipt. Use real hardware to check camera access, locking, background behavior and sync timing.

### Check interrupted navigation

Use a test account and a second device with the same tab open. Submit a slow test form on the iPhone or iPad. Tap a link before the response arrives. Only the link destination should appear on the second device. Repeat with a redirect after submission and check that the form result stays on the first device.

Type a draft, start loading a slow page and tap **Stop** before the new page appears. On a page with a draft, start a download that leaves the form on screen. In both cases, close the tab on the other device. Look for the draft in **Recovered**.

In a passwordless isolated Space, open a test download, tap **Download**, then tap **Save to Files…** when the transfer finishes. Leave the app with the Files picker open, then return. If the picker closed, the file should still be ready to save. Save it and verify its contents in the Files app. Repeat, then choose **Cancel** instead of saving. If a link arrives while the file is waiting to be saved, check that Preview waits until you save or cancel.

With VoiceOver, check that you can identify the selected tab, a selected Essential and whether a folder is expanded. In a protected Space, type a draft and choose **Lock Space**. Choose **Cancel** and check the draft. Choose **Lock Space** again and leave the app. The Space should lock immediately.

On iPad, use **⌘⇧Page Up** and **⌘⇧Page Down** to cycle between two open Spaces. Open a sheet and check that **⌘T** and the Space shortcuts leave it open.

### Check site data on iPhone or iPad

Choose the **MellowSiteChecks** scheme and press **⌘R**. Xcode installs **Mellow Checks** separately. If a physical device needs a unique bundle identifier, change only the **SiteCheck** configuration in the target’s build settings. Choose a new identifier ending in `.checks`. Changing **Debug** or **Release** does not update **SiteCheck**.

Keep the app in the foreground. First, it checks blocking in a new tab. Look for **Blocked** next to both **Page requests** and **Service worker requests**. Each check needs a working control request. It tests a direct request and a redirect to the same ad script. **Unavailable** means the worker check couldn’t run.

The next tab checks form privacy. It submits an empty form and follows a redirect to a receipt. The page reloads, then changes its address without leaving the page. Both receipt addresses should stay local. The next ordinary link should update the shared tab. The check then opens the same receipt address with an ordinary link. **Back** should keep the original receipt on this device, including a later address change on that page. **Forward** should share the separate visit to the same address. Look for the form privacy result.

The app then opens a local page in 20 new tabs, one at a time, and reloads each tab. Ordinary Spaces should share site data in the same [named WebKit store](https://webkit.org/blog/14423/building-profiles-with-new-webkit-api/). Each isolated Space should keep its own site data. The test also checks a protected Space with saved site data turned on, then clears one store at a time. A second protected Space leaves that setting off. Its site data should remain after the last tab closes and clear when the Space locks.

Look for the check result and the icon count. All 20 tabs should load the test icon. A missing icon won’t interrupt the site data checks. Choose **Copy results** to copy the Mellow build, system version, WebKit build when available, visit and icon counts, and each outcome. Copy the first report before starting the restart check. Paste it into a text editor on the same device within two minutes.

To check what survives a restart, tap **Save test data**. Wait until Mellow Checks reports that it saved data in five Spaces. Close Mellow Checks in the app switcher on your [iPhone](https://support.apple.com/en-us/109359) or [iPad](https://support.apple.com/guide/ipad/quit-and-reopen-an-app-ipad79518d15/ipados). Reopen it from the Home Screen within 30 minutes and tap **Check saved data**. Returning to the same running app doesn’t count as a restart.

Both ordinary Spaces should still share one store. Each of the two isolated Spaces and the protected Space should have its own store. Saved cookies, local storage and IndexedDB should survive in the right stores. Session cookies and session storage should be empty when each store first reopens. If the check expires or gets interrupted, tap **Clear test data** before trying again.

The test uses temporary browser data and no relay. Wait for the result on screen. If a check fails, note the visit number and message. Remove **Mellow Checks** to discard any remaining test data. Choose **MellowNext** again to run the browser.

## Mac

1. Extract `Mellow-Next-Apple-source.zip`. Open Terminal in the extracted `Mellow-Next` folder. Use macOS 14 or newer with Xcode, the command line tools, CMake, Ninja, Python 3.9 or newer and Rustup.
2. Run `scripts/desktop-lab.sh scripts/macos-app.sh` for Chromium. To include Gecko and uBlock Origin, first install the [Mac build prerequisites](https://firefox-source-docs.mozilla.org/setup/macos_build.html), Python 3.11 or newer, Node.js, rsync and 7-Zip, then run `MELLOW_WITH_GECKO=1 scripts/desktop-lab.sh scripts/macos-app.sh`. The first build downloads the engine components and can use several gigabytes of disk space. Chromium uses Mellow’s built-in blocker in both of these builds. Full uBlock Origin in Chromium needs a [patched runtime that you build yourself](CHROMIUM-UBO.md#build-the-mac-package). That build takes hours and hasn’t been tested on a Mac yet.
3. The builder prints `Local Mac test build at` and the full path to **Mellow Next.app**. Open that app. `mellow-lab` and `mellow-relay` are in `Mellow Next.app/Contents/MacOS`. The app uses a local ad hoc signature for testing on the Mac that built it. Use **⌘E** to select an engine when several are available.

In a Chromium tab, open **Developer Tools**. Click in the inspector, type in the search field, resize the window and close it. Check that the page still takes input and that **⌘L** works.

### Run the Mac checks

From the same Terminal window, run the checks while signed in to the Mac desktop. Replace the path with the one the builder printed.

```sh
python3 scripts/check-macos.py "/path/to/Mellow Next.app"
```

The command runs the checks available in this build. With both Chromium and Gecko, it includes the [renderer restrictions check](BUILD.md#check-renderer-restrictions). A WebKit build adds the site data check and a comparison at 100% zoom with each available engine. With both Chromium and Gecko, it also compares all three engines together. If the build includes WebKit tabs, the command also runs the WebKit tabs check. If a comparison runs, keep the Mac unlocked and the comparison window in front. WebKit can miss hover events when the Mac is locked. The checks use temporary browser data and local pages. They don’t need a relay.

Copy the printed version, the summary and the first error from any failed check. **SKIP** means the build lacks a required engine or WebKit tabs aren’t enabled. The command reports a failure if any check fails or times out. To rerun one WebKit check, use the commands below.

With Xcode 26 or newer, the source archive also lets you try the [Ladybird native check](LADYBIRD.md#native-check) and [compare the built-in trail guide](LADYBIRD.md#compare-the-built-in-trail-guide) with Chromium. For a comparison with the system WebKit, run `python3 scripts/ladybird-local.py --guide --engines Ladybird WebKit`. The Chromium and WebKit comparisons use a separate build and temporary profiles. The native check and both comparisons still need a native Mac run.

### Try WebKit in tabs and splits

This option is for local Mac testing on macOS 14 or newer. Use a fresh Mellow Next profile and test sites you control. It also enables [linked comparisons](#compare-webkit-with-chromium-or-gecko). For linked comparisons only, use `MELLOW_WITH_WEBKIT=1`.

```sh
MELLOW_WITH_WEBKIT_TABS=1 scripts/desktop-lab.sh scripts/macos-app.sh
app="/path/to/Mellow Next.app"
"$app/Contents/MacOS/mellow-desktop" --check-webkit-tabs
"$app/Contents/MacOS/mellow-desktop" --check-webkit-sites
```

Use the app path printed by the builder. Both checks run without a relay. The first checks the pane size and the full-screen setting, opens local pages in WebKit tabs, tests storage across tabs, reloads a page and checks an in-page address change. It must remove both test stores. The second [tests a restart](#check-webkit-site-data).

Open the app and press **⌘E** to switch a tab to WebKit. Try it next to Chromium in a split. Click in each pane, scroll, type accented text and check **⌘L**, **⌘T** and **⌘W** while the page has focus. Type a draft in WebKit, close that tab from another device and check the local recovery copy. Lock an isolated Space. Confirm **Lock Space** if asked and verify that no page or audio remains.

In an ordinary Space, start a video in the WebKit pane of a split. Use the player’s full-screen control. The video should fill the display. Press **Escape** and check that the split returns to its previous size and that keyboard focus returns to the page. Repeat the full-screen check after resizing the window. With the video in full screen, close the tab on a second device. The full-screen video window should close with the tab. Check that the other pane stays usable. Preview, isolated Spaces and linked comparisons keep WebKit’s full-screen option off.

Use HTTPS or a local test server on `127.0.0.1` or `[::1]`. Local pages stay on that origin. WebKit allows GET requests and blocks form submissions, downloads, uploads, new windows and media capture. Blocking uses WebKit content rules. Reload after changing protection. Muting pauses playback. Extension controls and the browser’s sign-in mode are unavailable in WebKit tabs.

### Check WebKit site data

On macOS 14 or newer, add `MELLOW_WITH_WEBKIT=1` to the Mac build command. Set `app` to the path the builder printed.

```sh
app="/path/to/Mellow Next.app"
"$app/Contents/MacOS/mellow-desktop" --check-webkit-sites
```

The check creates three test stores for one ordinary Space and two isolated Spaces. It opens new tabs, dismisses two Previews and restarts the test process. It then clears one isolated Space and checks that the other two stores still contain their own data. Look for confirmation that WebKit removed all three test stores. The check uses a local page and leaves your saved Spaces alone.

### Compare WebKit with Chromium or Gecko

Add `MELLOW_WITH_WEBKIT=1` to the Mac build command. You can leave out Gecko. In Terminal, set `app` to the path the builder printed and run the [Mac WebKit comparison](BUILD.md#mac-webkit-comparison).

```sh
app="/path/to/Mellow Next.app"
"$app/Contents/MacOS/mellow-desktop" --check-webkit-comparison Chromium,WebKit 100
```

The app checks both corner colors and the size of every captured frame before the first hover. Each list must receive one trusted wheel event for each scroll step, even if Mellow later adjusts the scroll position. A successful run then prints one line per engine after it leads a hover, a click and scrolling in both directions. The window closes automatically. The check uses a local page, a temporary profile and no relay.

To test your own page, open it in an ordinary Space. Press **⌘E** and choose **Compare with linked input…**. [Check the limits](BROWSER.md#compare-with-linked-input) first. Use a test site you control. Press **⌘D** to [**Compare pixels**](BROWSER.md#compare-pixels). Try a Retina display and a 1× display. Move the window while WebKit is capturing a frame. Check that a late snapshot doesn’t replace a newer frame. The automated comparison has run on Apple Silicon. Moving a window between displays still needs a manual check.

## Check the connection

Use the personal relay setup guide on the download page. The Windows and Android two-device test uses its own relay. To sync a Mac, iPhone or iPad with the other devices, use the personal builds on every device. Open a tab on one, verify the other sidebar changes without fetching the page, then select that tab on the other device. Try closing it, going offline and reconnecting.

The source archive includes the Rust code, the original Xcode project and the desktop builder. See `docs/BUILD.md` in that archive to build the iOS library from source. Use the `REVISION` file in the Xcode kit to identify the matching source commit.
