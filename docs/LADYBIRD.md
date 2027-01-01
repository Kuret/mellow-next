# Ladybird in Mellow Next

## Ladybird on Windows

The personal Windows x64 build includes the [Ladybird 2026.53.0 alpha](https://ladybird.org/posts/windows-alpha/). Extract the entire ZIP into a new folder. Close all Mellow Next windows before opening `mellow-desktop.exe` from that folder.

1. Open a test page in an ordinary Space. Press **Ctrl+E** and choose **Ladybird**. The tab now uses Ladybird. Back, Forward, Reload, page zoom, Find and the clipboard work in the tab.
2. To keep the current page open beside Ladybird, press **Ctrl+E** in the original tab and choose **Compare with Ladybird**. To browse in several engines at once, use [Compare with linked input](BROWSER.md#compare-with-linked-input).
3. You can also choose Ladybird as a default. Other devices keep that preference and use an available engine if they do not have Ladybird.

**Use test accounts and public pages.** Ladybird is still an alpha. In this build, Ladybird has no ad blocker and lacks downloads, file uploads, audio and a page accessibility tree. Motion can look jerky. Use another engine for sensitive information.

Ordinary Ladybird tabs share a profile on this device. Each passwordless isolated Space gets its own profile. The usual [history and sync settings](BROWSER.md#search-your-history) apply to these tabs. A [linked comparison](BROWSER.md#compare-with-linked-input) uses the profile of its Space. With Ladybird in the comparison, what you type stays in the leading pane. This build of Ladybird runs every script in the page’s own world, where the page could change what a script reports about a field. For clicks, the [helper](../crates/ladybird-browser/src/compare.rs) relies on Ladybird’s own list of elements and hit test. The offline lab below uses temporary profiles. Ladybird is unavailable in protected Spaces and Preview.

With **Keep site data after quitting** on, Ladybird keeps persistent cookies and local storage after you quit. Mellow Next starts Ladybird in [headless mode](https://github.com/LadybirdBrowser/ladybird/blob/8c03b3a8aaf0f50875439bf60deeab391c02b66d/Libraries/LibWebView/Application.cpp#L3155-L3190), which keeps IndexedDB and service worker registrations in memory only. Sites that use them may ask you to sign in again.

### Build or test the Windows package

Follow the [Windows cross-build instructions](BUILD.md#windows-and-macos). The personal build stages the official installer in a temporary Wine prefix and checks the [pinned runtime files](../scripts/windows-ladybird.sha256). It bundles the runtime under `ladybird`. The [Mellow helper](../crates/ladybird-browser/src/main.rs) starts that copy directly and uses a private socket for navigation, frames and input. It does not need a local web server or a separate installation of Ladybird.

On Windows, run the [native integration tests](../scripts/windows-ladybird.py) in a developer PowerShell with Rust and Python installed. Point the script at the browser in the extracted ZIP.

```powershell
python scripts/windows-ladybird.py --browser "C:\Mellow\ladybird\bin\ladybird.exe"
python scripts/windows-ladybird.py --browser "C:\Mellow\ladybird\bin\ladybird.exe" --window
```

The [native check](#native-check) below builds a separate lab helper from Ladybird source. The rest of this guide describes those lab builds.

## Where it can run

- **Linux** is the first target. Mellow's tests ran on x86-64 without a desktop session. A separate process owns the Ladybird event loop. Mellow reads frames, sends input and can close the process without linking the engine into the shell.
- **macOS** also has an [upstream alpha](https://ladybird.org/download/). [Elaris](https://github.com/obliqueco/elaris/blob/cd92a1214c591ccf1a8f35248ab178c7d03cae0f/README.md) runs its own UI on Apple Silicon. Start with the [native check](#native-check). Then test process isolation, signed helper bundles and a Retina display.
- **Windows** supports [Ladybird in browser tabs](#ladybird-on-windows). To build the lab helper from source, follow the [native Clang-CL instructions](https://github.com/LadybirdBrowser/ladybird/blob/8c03b3a8aaf0f50875439bf60deeab391c02b66d/Documentation/BuildInstructionsLadybird.md#L174-L203). Run the [native check](#native-check) in a Visual Studio developer shell.
- **Android and iOS** have no supported embedding route in the upstream builds we checked. Keep the existing engines on mobile.

## What Elaris showed

The [Elaris bridge](https://github.com/obliqueco/elaris/blob/cd92a1214c591ccf1a8f35248ab178c7d03cae0f/bridge/README.md) keeps Ladybird as the top-level CMake project. It exposes a C interface, maps the browser’s tabs to engine views and decides which sessions can access extensions. It can also keep an optional spare renderer.

Mellow adds a [build target](../helpers/ladybird/project.cmake) to Ladybird’s CMake project. The native check can build from unpatched upstream sources. The Linux snapshot lab applies patches for [text input](../helpers/ladybird/ime-target.patch), [file selection](../helpers/ladybird/file-target.patch), [download approval](../helpers/ladybird/download-target.patch) and [checkbox and radio button changes](../helpers/ladybird/edit-target.patch) to its cached Ladybird sources. The [helper](../helpers/ladybird/probe.cpp) uses [HeadlessWebView](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/HeadlessWebView.h). The helper communicates over the same pipes as other engine experiments. Recheck the helper and all four patches at every Ladybird upgrade. The browser never hands it sync keys or a personal profile. No Elaris code is bundled.

## Native check

The [native check](../scripts/ladybird-local.py) builds a separate [test program](../helpers/ladybird/local.cpp). It accepts no address or profile. It loads a built-in page, clicks a button, types a character, switches to a device pixel ratio of 2 and clicks again. It then returns to the original scale without changing the pixel dimensions of the frame. A wheel event must scroll the page. Every step checks the pixels in a new frame.

Use Python 3.12 or later and the [Ladybird build tools](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Documentation/BuildInstructionsLadybird.md). The first build needs internet access to get the pinned source archive and dependencies. On Linux, also install bubblewrap. On macOS, use Xcode 26 or newer. From the Mellow Next source directory, run the following command.

```sh
python3 scripts/ladybird-local.py --repeat 3
```

The native check and the snapshot lab can reuse the same Linux build. For a separate copy without the snapshot lab’s patches, run `python3 scripts/ladybird-local.py --root target/ladybird-native`.

On Windows x64, use a short build path in a Visual Studio developer shell with Clang-CL.

```powershell
py -3 scripts/ladybird-local.py --root C:\lb --repeat 3
```

Each successful run prints a JSON line with the revision, operating system, CPU architecture and timings in milliseconds. Use `--alpha` to try the Elaris revision. On macOS, the program uses [the same bundle path as upstream’s tests](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Tests/LibWeb/test-web/CMakeLists.txt#L27-L31). On Linux it runs inside a private network namespace. The native check does not add an engine to the browser.

On x86-64 Linux, the native check passed 25 times on each of three revisions, the alpha and both December snapshots. For the two snapshots, the median time from starting the test program to the first frame that showed the button was 356 ms on 28 December and 374 ms on 29 December. On the unmodified 29 December snapshot, the first run took 1,620 ms to that first frame. The other 24 runs took 326–384 ms. On both snapshots, the median time from the first click until the button changed color was 15 ms. These timings exclude process creation and display presentation. macOS and Windows runs are still pending.

### Compare the built-in trail guide

The [Ladybird guide helper](../helpers/ladybird/guide.cpp) can run in a Mellow Next window with Chromium, Gecko or WebKit. Use the 29 December snapshot with Rust and the [desktop build tools](BUILD.md). To check the helper without opening a window, run `python3 scripts/ladybird-local.py --check-guide`. Use `py -3` and add `--root C:\lb` in a Visual Studio developer shell.

For a side-by-side comparison with Chromium, run the command for your platform. Building CEF and Ladybird for the first time requires internet access.

```sh
# macOS or Linux
scripts/desktop-lab.sh python3 scripts/ladybird-local.py --guide
```

```powershell
# Windows x64
.\scripts\desktop-lab.ps1 py -3 scripts\ladybird-local.py --root C:\lb --guide
```

Choose **Ridge** in the Ladybird pane. Check that the other panes switch walks too. Scroll the list to the last stop and back. Press **Escape** to close the window. To lead with Chromium at 125% zoom, add `--engines Chromium Ladybird --zoom 125`. To include Gecko, set `MELLOW_GECKO` to the Mellow Next Gecko helper and use `--engines Ladybird Chromium Gecko`. On Linux you can also include `WebKit` after setting `MELLOW_WEBKIT` to the Mellow Next WebKit helper.

Ladybird renders a compiled copy of the trail guide and photo. Chromium, Gecko and the Linux WebKit pane load the same trail guide from a temporary loopback server. The Ladybird helper uses that server’s port to identify the comparison. It accepts no address, site files, extensions or saved profile.

On macOS, you can also try Ladybird beside the system WebKit without building Chromium. From the source directory, run the following command.

```sh
python3 scripts/ladybird-local.py --guide --engines Ladybird WebKit
```

The [macOS WebKit pane](../crates/desktop/src/page/comparison/macos.rs) displays the embedded guide in a [WKWebView](https://developer.apple.com/documentation/webkit/wkwebview) with a [temporary data store](https://developer.apple.com/documentation/webkit/wkwebsitedatastore/nonpersistent%28%29). GPUI draws the sidebar and controls over the native view. The experiment sends pointer and wheel events directly to that view. It still needs a Mac test with a mouse and trackpad.

On a Mac, check hover in both panes and confirm that each click gets one response. Change the leader and repeat. Resize the window, try 125% zoom and move it between displays. Check that the labels update and that no click passes through a menu. The [Linux WebKit test](../crates/host/tests/web/webkit.rs) verified the embedded document and scroll alignment at 100%, 125% and 200% display scale. AppKit input and placement still need a native Mac run.

On Linux, `--check-guide` passed with both unmodified December snapshots. A separate Linux build from the unmodified 28 December snapshot passed three runs of the native check. The first frame arrived in 348–367 ms. With both December snapshots, the [helper test](../crates/host/tests/web/ladybird_guide.rs) switched walks at 100%, 125% and 200% display scale. It worked with no HTTP server and made no connection to the guide port. We also ran the window with Chromium and Ladybird. In a separate four-engine test, Ladybird led a hover, a click and scrolling in both directions. The first run paused because the embedded page had a different address from its peers. Mellow now identifies this document by the guide’s exact loopback address. The other comparison checks still reject `about:srcdoc`. Three repeat runs passed on Sway and one on Hyprland.

For an automated run, replace `--guide` with `--verify-guide` in any of the commands above. Keep the test window open and leave the pointer outside it. Each engine takes a turn leading the comparison. The check hovers over the other walk, clicks it once and scrolls the list of stops to the end and back. It checks every pane after each step. The window closes when the check finishes. An extra click, a mismatch or closing the window early fails the run.

This check uses the [same input code](../crates/desktop/src/page/comparison/guide.rs) as the interactive comparison. The [test page](../helpers/ladybird/guide-check.html) reports which walk is selected, how many clicks and trusted wheel events it received, which button is under the pointer and where the list stopped. It uses a shorter header in small panes. Check window placement and try a physical mouse, keyboard and touchpad separately.

On Linux, all four engines took the lead at 100%, 125% and 200% page zoom on both Sway and Hyprland. In a short pane, Chromium scrolled 49.3% of the list in one step. The other three panes stopped at the same point. The check now verifies each intermediate scroll position before scrolling again. Closing the window during startup failed the run as expected.

The Rust code passed type checks for Windows and macOS. The native Ladybird build and the window still need testing on those systems. The guide does not add Ladybird to the browser’s saved engine choices.

## Run the experiment

Use the [upstream Linux build dependencies](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Documentation/BuildInstructionsLadybird.md) plus Rustup, bubblewrap, jq, patchelf and util-linux. The test machine used Qt 6.12, Clang 23 and Rust 1.98.0. Enable unprivileged user namespaces for the test account. The first run downloads build dependencies. Allow space for a separate build tree for each revision.

```sh
JOBS=8 scripts/ladybird-lab.sh
JOBS=8 scripts/ladybird-lab.sh --snapshot
```

The first command pins [2026.52.1](https://github.com/LadybirdBrowser/ladybird/tree/20fa4e74ebbca7b0db7c9ecd9ccc37f28756c649), the revision used by Elaris. The second pins the [29 December snapshot](https://github.com/LadybirdBrowser/ladybird/tree/ebac2eb1103983c7835847bcf6be3c62067b50bb). Use `--previous` for the [28 December snapshot](https://github.com/LadybirdBrowser/ladybird/tree/2be9ce865c9f1355aa58823c8edc3bc177519b55) from the earlier tests. Several source links below still pin that revision. The script checks each source archive and the unmodified [uBlock Origin packages from Mozilla](https://addons.mozilla.org/en-US/firefox/addon/ublock-origin/versions/) against the [pinned SHA-256 values](../helpers/ladybird/pins.json). It uses 1.78.2 on all three builds and starts the upgrade test on each snapshot with 1.78.0. It runs the tests with only loopback networking, a temporary home and a read-only engine installation.

To run the window test, first run `scripts/ladybird-lab.sh --snapshot`. Use the [Linux WebKit setup](BUILD.md#webkitgtk-on-linux) and the [private display tools](BUILD.md#time-the-original-sync-lab). Set `MELLOW_BIN` to the extracted Linux `Mellow-Next` directory with all three packaged engines. The lab uses stock CEF, so build that package without `MELLOW_CHROMIUM_UBO_WORK`.

```sh
scripts/ladybird-window.sh
scripts/ladybird-window.sh --sites
scripts/ladybird-window.sh --fullscreen
scripts/ladybird-window.sh --preedit
scripts/ladybird-window.sh --reader
```

The [window test](../scripts/ladybird-window.sh) builds the experimental desktop app in `target/ladybird/desktop`. The two clients, the test site and the relay run in a private network namespace on a headless Wayland display. The first command runs **Compare with linked input**. The lab build offers Ladybird in this menu only at the test site’s `/case/compare` address. The Ladybird pane supports pointer input and navigation keys. It rejects text entry. The helper also checks the address and refuses to start if a network interface other than loopback is present. It receives no personal profile or sync credentials. No Ladybird preference is stored or sent to other devices.

The second command tests [Space locks](#space-locks-in-the-browser). It starts a private D-Bus session and a temporary GNOME keyring. It routes only `/field-check` and `/field-check?save` on the test server’s port to Ladybird.

The third command plays a video on `/lookout` next to a Chromium pane. The fourth checks Japanese composition with a Wayland input method on `/preedit`. The fifth checks [screen reader access](#screen-reader-checks) on `/reader` and needs the [AT-SPI test tools](BUILD.md#reproduce-the-checks). Each run gives Ladybird access only to its own test page.

## Compare your own static site

Use this Linux lab for an app or component you can run entirely offline. Build a test copy in a directory such as `dist` with `index.html` at the top level. Remove API keys, personal data and build metadata. Use only sites you trust.

Follow [Run the experiment](#run-the-experiment) and use the snapshot build. Install Sway, swaymsg, grim and a software Vulkan driver such as Mesa Lavapipe. Keep `MELLOW_BIN` set to the extracted Linux `Mellow-Next` directory. Run the interactive commands in a Wayland session. All commands with `--save` also work over SSH with no display.

```sh
scripts/ladybird-window.sh --site ./dist
scripts/ladybird-window.sh --site ./dist --spa
scripts/ladybird-window.sh --site ./dist --save ./engines.png
scripts/ladybird-window.sh --site ./dist --engines Gecko Ladybird --width 1152 --height 768 --save ./pair.png
scripts/ladybird-window.sh --site ./dist --engines Gecko Ladybird --width 1152 --height 768 --zoom 125 --save ./zoom.png
```

By default Ladybird leads Chromium, Gecko and WebKit. To choose another combination, list Ladybird and one or more other installed engines after `--engines`. The first engine leads. Use the sidebar to switch leaders, change what the other panes do or restart the comparison. Press **Escape** to close.

To try the same text in every engine, choose **Mirror clicks and typing**, then [**Insert “Café 42”**](BROWSER.md#try-the-same-sample-text) and click an empty text field outside a form in the leading pane. Each engine supplies the sample text locally. Press **Escape** to cancel.

To test a form, choose **Use separately**, click a field and type made-up text. Only that pane gets the text. Ladybird ignores typing in password fields and has no paste command. The page can read what you type. The lab asks before it discards your edits.

With `--save`, the launcher waits for all engines to display the same address and report their viewport sizes. Use `--delay 2` to give an animation two seconds to settle. Choose a new PNG file for each run. The default window is 1820 × 960.

Use `--zoom` to start at a page zoom from 50% to 200%. The last two examples keep the window size constant so you can check where a responsive layout changes. The labels under the panes show each engine’s viewport width and height in CSS pixels. The [window test](../scripts/ladybird-site-smoke.py) verified that a CSS media query changed the background in both Gecko and Ladybird at 125% zoom.

The [launcher](../scripts/ladybird_site.py) copies the site into memory. It accepts HTML, CSS, JavaScript, WebAssembly, JSON, web manifests, images and fonts. The limits are 16 MiB per file, 64 MiB total and 2,048 files and folders. Hidden files, symbolic links, hard links and special files stop the run. Remote services, frames and form submissions are unavailable.

The site opens at `/case/compare`. Use relative or root-relative asset URLs. You can open other HTML files in the same site. A link to `/views/` loads `views/index.html`. The panes also follow address changes made with `history.pushState` and `history.replaceState`. If the engines disagree on the destination, the other panes show **Different page**.

For a single-page app, add `--spa`. The lab starts at `/` and serves `index.html` for page requests to paths such as `/walks/ridge` when there is no matching file. Missing assets such as `/scripts/map.js` still return 404.

The browser runs on a private Sway display. The app and its loopback server share a private network namespace. The launcher uses temporary profiles and starts no relay. The [window check](../scripts/ladybird-site-smoke.py) runs with `python3 scripts/ladybird-site-smoke.py`. It also needs Pillow and wtype. It checks the two saved images, then tests linked input across pages and app routes in all four engines on a second private display. The window check then separates the panes and types a [sample word](../crates/wayland/examples/smoke-keys.rs). The Ladybird field receives it once. The password field and the three other engines receive no text.

### Test an app that calls an API

For a page that calls `fetch('/api/stops?walk=ridge')`, save the following as `responses.json` next to `dist`. Use made-up data. Any page in the comparison can request these responses.

```json
{
  "/api/stops?walk=ridge": {"json": ["North", "South"]},
  "/api/details": {"status": 503, "json": {"reason": "Offline"}},
  "/api/note": {"status": 204}
}
```

```sh
scripts/ladybird-window.sh --site ./dist --spa --responses ./responses.json --save ./offline.png
```

All engines get the same responses. The path and query must match exactly, including the order of the parameters. A different query on a listed path returns 404, even with `--spa`. GET returns the `json` value. HEAD returns only the headers. The lab rejects methods other than GET and HEAD and never contacts the real API.

The default status is 200. You can also use 201, 202, 204 or a status from 400 to 599. Omit `json` only for 204. Use 1 to 256 entries in a UTF-8 file of up to 1 MiB. Keep it outside the site directory. Use root-relative paths that don’t match any site file or `/case/compare`.

### Repeat a comparison over SSH

Add one `--step` per action before `--save`. In the [standalone lab](#build-the-standalone-linux-lab), this example selects **Ridge** in all four panes and scrolls the list of stops.

```sh
./Mellow-Ladybird --site ./example --step hover 280 340 --step click 280 340 \
  --step scroll 145 595 720 --save ./ridge.png
```

Count CSS pixels from the top left of the page in the leading pane. Leave out the sidebar and the window frame. Save a first screenshot and check the viewport sizes. Keep the same window size and zoom for the next run.

| Step | What it does |
|---|---|
| `hover X Y` or `click X Y` | Move to a point or click it once. |
| `sample X Y` | Insert “Café 42” in the same empty field in every pane. No other text is accepted. |
| `drag X Y END_X END_Y` | Press, move to the second point and release. |
| `scroll X Y DY` | Scroll at this point. Use 1 to 720 to go down or −1 to −720 to go up. |
| `lead Gecko` | Make one of the selected engines lead the remaining steps. |
| `viewport 390 844` | Give every engine a fixed page size. Put this first to set the size before the page loads. |
| `viewport fit` | Fit pages to their panes again. |
| `zoom 125` | Change page zoom in all panes. Use 50% to 200%. |
| `key Tab` | Send a navigation key. Other choices are `BackTab`, `Left`, `Right`, `Up`, `Down`, `Home` and `End`. |
| `wait 400` | Wait at least this many milliseconds. Use 1 to 5000 per step and up to 15 seconds in total. |
| `differences` | Capture the frames and highlight differences from the leader. Use this as the final step. |
| `differences exact` | Count every pixel difference, including alpha. |

Use widths from 160 to 1920 and heights from 120 to 1920, up to 2,304,000 pixels per page. A fixed size changes the page layout. `--width` and `--height` still set the window size, including for the saved PNG. The [live comparison](BROWSER.md#compare-page-sizes) also offers five presets.

Each run accepts up to 32 steps. Mellow waits for linked input to settle between steps. The run stops if a pane misses a control, a point falls outside the page or a form needs independent input. The launcher saves that view, reports the step and engine and exits with status 1. A successful run only means the sequence finished. Check the image for differences in layout or behavior.

### Highlight differences

To see where engines drew different pixels, add `--step differences` at the end of the sequence.

```sh
./Mellow-Ladybird --site ./example --step click 280 340 \
  --step scroll 145 595 720 --step differences --save ./changes.png
```

The PNG shows the leading pane in color as the reference. The other panes highlight differences in orange. The terminal prints the pixel counts for each comparison. By default, Mellow counts a pixel if any color or alpha channel differs by 16 or more on a scale of 0 to 255. Use `--step differences exact` to include them. In a live comparison, [**Compare pixels**](BROWSER.md#compare-pixels) lets you change the reference and switch between the original frames and the highlights.

Add `--step wait 500` before `--step differences` to let an animation settle for half a second. The launcher’s `--delay` controls how long it waits to save the PNG after the frames have been captured.

## Build the standalone Linux lab

After [building the snapshot](#run-the-experiment), keep `MELLOW_BIN` set to the extracted Linux `Mellow-Next` directory with Chromium, Gecko and WebKit. Install zstd. The [packaging script](../scripts/ladybird-package.sh) puts all four engines and [a trail guide](../helpers/ladybird/example.html) in a separate archive. The archive includes the [runtime requirements](../helpers/ladybird/README.md) and license notices.

```sh
scripts/ladybird-package.sh
(cd target/dist/ladybird && sha256sum --check Mellow-Ladybird-Linux-x64.tar.zst.sha256)
out=$(mktemp -d)
tar --zstd -C "$out" -xf target/dist/ladybird/Mellow-Ladybird-Linux-x64.tar.zst
python3 scripts/ladybird-site-smoke.py --kit "$out/Mellow-Ladybird"
```

The last command checks the extracted folder. On x86-64 Linux, the check saved Gecko and Ladybird comparisons at 100% and 125% zoom. With Ladybird leading, all four engines followed the hover and click. In the trail guide they switched walks and scrolled to the final stop and back.

To try the extracted lab over SSH, open its `Mellow-Ladybird` folder and run `./Mellow-Ladybird --site ./example --save ./engines.png`. Replace `./example` with the directory containing your own static site. This launcher needs no Rust toolchain or source checkout. Its desktop executable refuses to start as a browser, open saved profiles or run engine checks. It only starts a comparison on a private loopback network.

## What passed

On the alpha and both snapshots, the [host tests](../crates/host/tests/engines.rs) found a button in a rendered frame, clicked it, entered text, resized the page and verified that the button moved after wheel input.

The control run delivered the test requests to the server. With Ladybird's native blocker alone, direct and redirected ad requests disappeared from the server log. Service worker ad requests were also absent from the server log. The test ad disappeared from the page.

In a separate run, Ladybird's native blocker was off. The signed Firefox extension registered its request listener. The test wrote rules through the uBlock Origin dashboard and read them back. The same requests were blocked and the ad disappeared. Only the extension run set the marker from the test scriptlet. A control request succeeded in every case.

The alpha logged an exception involving `self.wrappedJSObject` despite passing the page tests. The snapshot includes [support for that property](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWeb/Bindings/Rust/src/web_extensions/page_access.rs#L92-L108). All ten repeated snapshot runs passed without that exception. One optional list from `pgl.yoyo.org` was unavailable offline. These checks cover the test rules. Updating the public lists still needs a network test.

Both snapshots passed the 43 profile tests on Linux. The [signed upgrade test](UPDATES.md#check-the-offline-ladybird-lab) extracted the 29 December snapshot and uBlock Origin 1.78.2 into a temporary directory. That build kept the 28 December profile’s saved sign-in and filter rules while a separate profile stayed empty. The extracted download also passed all four engines’ linked input checks.

## uBlock Origin controls and upgrades

The snapshot runs the extension’s own [toolbar popup](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/ExtensionPopup.cpp#L307-L336). Ladybird initially treated each tab as the active tab of a separate window. Mellow [reports one window per profile](../helpers/ladybird/profiles.h) with one active tab. The [popup test](../helpers/ladybird/ublock.h) checked the tabs visible to the extension and the site its popup controlled. It repeated the check after switching tabs, closing a tab and closing the ordinary profile. The isolated profile saw only its own tab.

- **Site exceptions.** Clicking the power button disabled filtering on the test site. After restarting, the script loaded, the ad appeared and the scriptlet marker was absent. The same site stayed filtered in an isolated Space. At 150% display scale, a second click on the power button restored filtering. Clicking outside the popup dismissed it without sending that click to the page.
- **Dashboard and logger.** In ten consecutive runs, the popup opened both tools. Ladybird received a tab request for the dashboard and a [popup request for the logger](https://github.com/gorhill/uBlock/blob/1.78.2/src/js/utils.js#L53-L75). Mellow [reports the logger popup separately](../helpers/ladybird/extension_page.h) and shows either tool over the original page. Reloading that page added a blocked script to the logger. Typing in the filter field hid the entry. Deleting the text brought it back.
- **My filters.** A [keyboard test](../crates/host/tests/web/partitions.rs) replaced a set of network rules, cosmetic filters and a scriptlet with one cosmetic rule. After restarting, the script loaded and the scriptlet marker was gone. The rule still hid the ad. While checking the rendered editor, we found that Fontconfig could select a symbol font, so punctuation did not appear. The lab now supplies [Fontconfig aliases for text fonts](../helpers/ladybird/fonts.conf).
- **My rules.** The first keystrokes in the dashboard could arrive before the editor had focus. Mellow now waits up to 250 ms for the editor after a click. In eight consecutive runs, the [test](../crates/host/tests/web/dynamic.rs) enabled advanced mode, entered a temporary block, saved it and committed it. The block survived a restart. The script still ran under a different hostname and in a separate profile.
- **Filter lists.** The [filter list test](../crates/host/tests/web/filter_list.rs) used the dashboard to import a list from a local server. Its first rule blocked one script. An update redirected the download to a second local server. After the update, the old script ran again. After both servers stopped and the helper restarted, the new rule blocked a different script. A separate profile could still load the second script. No public lists were downloaded.
- **Crashes and stalls.** When [Ladybird restarted a crashed extension](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/ExtensionBackgroundPage.cpp#L363-L381), a blocked script reached the local server. The snapshot helper now [watches the background page](../helpers/ladybird/extension_guard.h). It stops the profile on a crash or after three missed checks. In six consecutive runs, the [failure test](../crates/host/tests/web/ladybird_process.rs) covered three cases. It crashed the extension, suspended it and crashed it with requests waiting. In each case both tabs stopped, no further script requests arrived and the saved filters worked after a restart.
- **Element picker.** In 12 consecutive runs, the [same test used for Gecko and Chromium](../crates/host/tests/web.rs) opened the picker, highlighted the target element and clicked **Create**. The rule hid that element after reloading the page and after restarting Ladybird.
- **Extension upgrade.** Changing the path of the XPI made Ladybird reject the new package. [Ladybird binds an extension ID to its first installation path](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/Rust/src/web_extensions/extension_uuids.rs#L11-L19). The [upgrade test](../scripts/ladybird-lab.sh) now mounts each verified version at the same read-only path in a fresh test environment. Only the saved profile and its owner and store IDs carry over. All 10 upgrades from 1.78.0 to 1.78.2 kept the sign-in, site storage, picker rule, network rule, cosmetic rule and scriptlet. A new isolated profile started empty.

These tests use local pages. They do not establish which permissions a third-party extension should receive. The release builds do not offer Ladybird.

## First frame and rendering cost

The [animation test](../crates/host/tests/web/graphics.rs) starts a new Ladybird profile, loads a local WebGL 2 canvas and checks the color of opposite corners of the frames delivered to the Rust host. Across five Linux runs with the 28 December snapshot, the first complete frame arrived in 407–508 ms, with a median of 447 ms. The clock includes starting the helper. It stops before the desktop draws the frame.

Each of the five runs sampled every scale for three seconds. The table shows medians. The [resource check](../crates/host/tests/web/process_cost.rs) counted CPU time and proportional memory use (PSS) across the six helper processes. CPU time adds work across threads, so it can exceed the wall time between frames.

| Frame size | Frames per second | p95 gap | CPU time per frame | Memory at end |
|---|---:|---:|---:|---:|
| 1280 × 720 | 59.8 | 19.3 ms | 11.4 ms | 232 MiB |
| 1920 × 1080 | 60.0 | 21.1 ms | 21.0 ms | 242 MiB |
| 2560 × 1440 | 59.0 | 22.2 ms | 30.0 ms | 256 MiB |

This run used ANGLE with Mesa llvmpipe for software rendering. Filling a canvas with one color is a small workload. Measure a real page, the desktop compositor, energy use and multiple active tabs before treating these numbers as typical browsing costs.

## Linux GPU frames

The [snapshot helper](../helpers/ladybird/graphics.h) can send the shell a DMA-BUF for each frame. Ladybird [reuses its own buffers](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/PageBackingStores.h#L21-L43) as soon as the view advances. The helper uses Vulkan to copy the visible pixels once into a separate linear image before it returns control. The shell can keep that image as long as it needs. The test held the first texture through three seconds of animation and checked that every pixel stayed the same.

Only the disposable test profile can use this path. To try it, choose a render node you can access and part of the GPU name that WebGL reports. The following commands use the Radeon 610M on the test machine.

```sh
export MELLOW_TEST_RENDER_NODE=/dev/dri/renderD129
export MELLOW_RENDERER_MATCH="Radeon 610M"
scripts/ladybird-lab.sh --snapshot
scripts/ladybird-window.sh --graphics
```

The snapshot lab measures the same animation twice, first with pixel data sent through a pipe and then with DMA-BUF. The table shows medians across five runs of each. CPU time and PSS cover the six helper processes. They exclude the test reader, shell, display compositor and GPU work.

| GPU output | Frame size | Frames per second | p95 gap | CPU time per frame | PSS |
|---|---|---:|---:|---:|---:|
| Pipe | 1280 × 720 | 60.1 | 17.9 ms | 2.06 ms | 249 MiB |
| DMA-BUF | 1280 × 720 | 60.3 | 17.5 ms | 1.07 ms | 249 MiB |
| Pipe | 1920 × 1080 | 60.2 | 17.9 ms | 4.22 ms | 260 MiB |
| DMA-BUF | 1920 × 1080 | 60.0 | 17.5 ms | 0.94 ms | 249 MiB |
| Pipe | 2560 × 1440 | 59.9 | 19.0 ms | 7.81 ms | 283 MiB |
| DMA-BUF | 2560 × 1440 | 60.0 | 18.3 ms | 1.00 ms | 251 MiB |

The initial GPU run took 1.1 s to deliver its first complete frame through the pipe. In the repeated tests, the median was 510 ms through the pipe and 564 ms with DMA-BUF. The biggest saving was CPU time during continuous animation.

In the [Sway window test](../scripts/graphics-smoke.py), GPUI imported 59.8, 59.9, 58.9 and 60.2 images per second at 100%, 150%, 200% and 100% scale. At each scale the test saw 16 distinct frames on the virtual display, checked both corners and opened Finder over the animation. These rates measure imports into GPUI. They do not measure screen refresh. The same display checks passed when the shell used Lavapipe and read the images back. To repeat that check, set `MELLOW_TEST_WINDOW_ICD` to the path of a Lavapipe driver manifest under `/usr` and rerun `--graphics`.

The stock snapshot reported ten [Vulkan pipeline barrier errors](https://docs.vulkan.org/refpages/latest/refpages/source/vkCmdPipelineBarrier.html#VUID-vkCmdPipelineBarrier-pImageMemoryBarriers-02819) in one animation run. For images in the general layout, [Skia](https://github.com/google/skia/blob/e7c90ecca9444fe09598f1630ab7cee2c0ee027a/src/gpu/ganesh/vk/GrVkImage.cpp#L320-L357) allowed host writes but left the host stage out of the barrier. The GPU lab [builds a separate Skia library](../scripts/tests/ladybird-skia.sh) with [that stage included](../helpers/ladybird/skia-host-stage.patch). The change applies only inside the GPU lab. Check whether each new upstream version still needs the patch.

With `MELLOW_TEST_RENDER_NODE` and `MELLOW_RENDERER_MATCH` set, run `MELLOW_LADYBIRD_VALIDATE=1 scripts/ladybird-lab.sh --snapshot` to enable the Khronos validation layer in the helper. The test checks that the Vulkan loader activated the layer. With the patch, both the pipe and DMA-BUF tests finished with no validation errors. The window test runs validation automatically and passed with both GPU import and readback.

## Four engines in one window

With the snapshot, Ladybird led a hover and a click. The same button appeared on opposite sides in different panes. All four engines followed the click to the same address. Chromium then led a drag and a nested scroll in both directions. The lists had different lengths. In one run all four scroll positions were within 0.1 percentage points of each other.

In the four-pane test, choosing **Lead** under the Chromium pane switched control from Ladybird without clicking the page. A narrow window placed the four panes in two rows. All four panes had the same viewport size.

When two buttons said **Remove** and two said **Keep**, Mellow paused without clicking any of them. A second comparison opened just WebKit and Ladybird. It repeated the click and stopped on the same disagreement. The second client received only the original WebKit tab.

The [Hyprland test](BUILD.md#run-on-hyprland) also passed the four-engine comparison, site-data checks over HTTPS, full-screen video and Japanese composition. It used a private virtual output on a Linux host over SSH. Physical displays and input devices still need a separate check.

The snapshot's [input checks](../crates/host/tests/web/ladybird.rs) also exercised zoom and rejected a password field, a form submission and navigation away from the test page. The lab uses the [same hit test](../crates/compare/src/target.js) as the other engines. The helper runs it through a fixed script in the test document. The helper has no remote debugging port. Use this setup only with controlled test content.

## Video and text input

In the Linux window, video in the Ladybird pane filled the display. Escape and the page’s exit button both restored the split and sidebar. With F11 already on, the window stayed in full screen after the video exited. Neither pane reloaded. On Hyprland, the first run timed out waiting for the video to reach the right edge. Five consecutive repeats passed. Each covered the player on its own page and in a frame from another origin. In six separate [WebM playback tests](../crates/host/tests/web/video.rs), the host counted 32 distinct frames by brightness in four seconds on each run. The clip has no audio.

The [Wayland test](../scripts/browser-smoke.py) checked Japanese text conversion, cancellation and switching to Finder during composition. A late result never reached the field. After Ctrl+C, the next keystroke arrived without a stray key release. A separate [keyboard test](../crates/host/tests/web/ladybird_profiles.rs) checked punctuation, accented characters, emoji and editing with arrow keys. These results cover the test form. The built-in guide comparison still excludes typing.

### Sound in a private Linux session

Ladybird’s [headless mode](https://github.com/LadybirdBrowser/ladybird/blob/ebac2eb1103983c7835847bcf6be3c62067b50bb/Services/AudioServer/main.cpp#L90-L99) discards the mixed audio. The [test helper](../helpers/ladybird/view.h) keeps the off-screen view and gives Ladybird’s [sandboxed audio service](https://github.com/LadybirdBrowser/ladybird/blob/ebac2eb1103983c7835847bcf6be3c62067b50bb/Libraries/LibWebView/HelperProcess.cpp#L302-L317) a private PipeWire output. The test process can reach only local test pages. It has no access to the machine’s sound devices. The offline comparison stays silent.

After [building the snapshot](#run-the-experiment), install the [audio test dependencies](BUILD.md#linux-page-audio) and run the following commands.

```sh
rev=$(jq -er .snapshot.revision helpers/ladybird/pins.json)
build="$PWD/target/ladybird/$rev/src/Build/release"
scripts/test-audio.sh "$build" --ladybird
scripts/test-audio.sh "$build" --window ladybird
```

Three runs measured sound from two WebM videos and a Web Audio oscillator. Muting one tab left the other audible. The mixer showed the name Ladybird and no page title or address. In the window test, a video in a protected Space played in full screen. Ctrl+M muted the tab and restored sound. Locking the Space stopped playback even with the helper suspended.

### Text input on long pages

The [test form](../crates/host/tests/web/ladybird_profiles.rs) sends 24 Japanese composition updates and commits the final text. It checks every intermediate value. The same test then adds 4,000 list items below the form and repeats the conversion. After the patch, the median time for the whole sequence on the long list fell from 340 ms to 16 ms. The short form took 16 ms before and after the patch. Each median covers ten runs on one Linux machine. The test checks for the final title every 8 ms.

[Ladybird defers accessibility focus notifications](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Services/WebContent/PageClient.cpp#L1330-L1348). To avoid sending a late conversion to another field, the first prototype requested the entire accessibility tree after each update. The [text input patch](../helpers/ladybird/ime-target.patch) records the focused field in the renderer and drops later updates if that field loses focus. Moving away cancels the conversion even when the page immediately restores focus to that field. The tests cover the short form and the form with 4,000 list items. Embedded frames, physical keyboards and other platforms still need testing.

## Site data and crash recovery

The [profile tests](../crates/host/tests/web/ladybird_profiles.rs) use a separate mode of the snapshot helper. They run in a private network namespace with temporary empty directories. The tests do not use the browser’s own Spaces or profiles.

- **Sharing.** Two tabs in one profile shared a sign-in cookie, local storage, IndexedDB, Cache Storage and a service worker registration. Session storage stayed with its tab. Two other profiles opened the same site with no stored data. After signing in and reopening both, we cleared one. The other two profiles stayed signed in. The [same test](../crates/host/tests/web/partitions.rs) passed on Linux with Chromium, Gecko and WebKit, and under Wine with Chromium and Gecko.
- **Restarts.** Ladybird [keeps some data in memory](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/Application.cpp#L3143-L3184) when another process might share the headless profile. The test gives a single process exclusive access to each saved profile. At shutdown the helper closes the [cookie jar](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/CookieJar.cpp#L196-L209) before releasing the profile. Across 30 consecutive runs a saved cookie survived an immediate restart, a session cookie expired on restart and clearing removed all the tested data.
- **Closing mid-paint.** The Ladybird helper lost a saved cookie when Mellow closed the reply pipe during a paint. [Ladybird’s Qt app](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/UI/Qt/main.cpp#L110-L116) ignores SIGPIPE. Mellow’s helper now ignores SIGPIPE too, so it can finish saving after a failed write. [Ten consecutive runs](../crates/host/tests/web/ladybird_process.rs) closed the reader before the next heartbeat. The sign-in survived each restart.
- **Drafts.** In the first [renderer crash test](../helpers/ladybird/profiles.h), crashing one tab destroyed a draft in a second tab on the same site. Ladybird [shares a renderer by origin](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/Settings.h#L97-L131) by default. The profile helper now uses a separate renderer per tab with site isolation on. In 11 consecutive runs the surviving tab kept its draft and accepted further input. Reopening the test page in a new tab kept the sign-in.
- **Extension settings.** The test saved a network rule, a cosmetic rule and a scriptlet in uBlock Origin. After restarting the helper, all three applied to the first page without opening the dashboard. In a separate profile on the same site, the script loaded, the element stayed visible and the scriptlet marker was absent. Clearing the first profile removed the rules. Five consecutive runs passed.
- **Permissions.** The helper refuses site permission prompts. The [test page](../crates/host/tests/web/permissions.rs) received no access to notifications, location, microphone or camera. The test machine supplied no audio or video devices. Repeat with working devices before drawing conclusions about capture.
- **Files and external links.** The first [file test](../crates/host/tests/web/ladybird_process.rs) saved a file from a download link and an HTTP attachment in the temporary home’s Downloads folder without a prompt. Ladybird [chooses a default download path](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/WebContentPage.cpp#L138-L149) even when the shell has no save dialog. [Mellow now refuses that default](../helpers/ladybird/view.h). In ten consecutive runs with temporary and saved profiles, neither file appeared. The file picker returned a cancellation with no selection. A link to an external app left the test page open and responsive. The network namespace contained only the test server. The test environment had no external app for that link.
- **Display scaling.** With [device pixel ratios](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/ViewImplementation.cpp#L4877-L4880) of 1, 1.25, 1.5 and 2, the same control received clicks, drags and scrolling. Across 14 runs, we changed one tab’s scale while keeping its pixel dimensions constant. A second tab kept its original scale.
- **Text input.** The [composition test](../crates/host/tests/web/composition.rs) covered Japanese text conversion, cancellation, repeating a conversion candidate and typing two conversions in a row. A site moved focus during input or a composition update. The next field received only the new typing. The [long page check](#text-input-on-long-pages) also covers a delayed change of focus.
- **Process isolation.** The [Linux test](../crates/host/tests/web/ladybird_process.rs) identified the process rendering the page. It had no effective capabilities, could not gain privileges on exec and had more [seccomp filters](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Services/RendererSandboxLinux.cpp#L16-L52) than its parent. This check covers one renderer in a private test environment.
- **Busy page.** The helper answered while a page was busy. The [renderer check](../helpers/ladybird/comparison.h) waited for the page itself to respond without running JavaScript in the tab.
- **Stalled helper.** With the profile process suspended, the host discarded its frames and events immediately. A second profile still accepted typing. Reopening the first waited for the old writer to stop and restored the last saved sign-in. The old helper, its observed children and its temporary directory were gone. Three consecutive runs passed.

### Screen reader checks

The [Linux helper](../helpers/ladybird/accessibility.h) reads [Ladybird’s accessibility tree](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/AccessibilityTreeManager.h#L21-L35). It sends the desktop app up to 384 items and 28 KiB of labels. Form values stay out of those labels. On a long page, the helper reserves room for the focused control even if earlier items fill the list.

The first window test could read the button but could not press it. Mellow had assumed the new page already had keyboard focus. The desktop now sends each engine the actual focus state the first time it displays a page. In three consecutive Hyprland runs, a [test client](../scripts/reader_test.py) on a private AT-SPI bus pressed the button, followed keyboard focus and toggled a checkbox twice. Opening Finder, switching Spaces and locking the Space each removed the page from the accessibility tree.

In ten [helper test runs](../crates/host/tests/web/ladybird_process.rs), changing the button label invalidated an earlier request to press it. The heading kept the same ID. The helper also ignored stale requests after the page was hidden or shown again. Test with Orca, embedded frames and a physical keyboard before relying on this for navigation.

### Download approval

The [offline download test](../crates/host/tests/web/ladybird_process.rs) opens one page in a temporary profile. Only that page can offer a download. The [snapshot patch](../helpers/ladybird/download-target.patch) lets Mellow hold the original response to a top-level GET while it waits for approval. [Ladybird’s downloader](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/FileDownloader.cpp#L226-L252) then writes the approved response to a numbered temporary file. The suggested name never determines the path. The host can collect the file once. Downloads stay off in the comparison window.

In ten consecutive runs, the test saw no file before approval. Hiding the tab cancelled the offer. A second tab could neither accept the offer nor collect the file. The server saw no second request. The [transfer tests](../crates/host/tests/web/downloads.rs) also checked a redirect that needed the current sign-in cookie, cancellation during a slow transfer, a download link and a refused form submission. The helper accepts only three paths on the same local origin and requires a known size of at most 16 MiB.

### File selection

Only the [offline file selection test](../crates/host/tests/web/ladybird_profiles.rs) can pass files to Ladybird. It uses a temporary profile and files it creates itself. The comparison window has no file picker.

In ten consecutive runs, the page read the approved copy after the original changed. It also sent two files with the same name and different contents in one form. Neither file exposed its source directory. A second tab stayed responsive and could not complete the first tab’s file request. The renderer blocked file requests from an embedded frame and a directory control.

The [view callback](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/ViewImplementation.cpp#L4402-L4424) tells the host which file types the page accepts and whether it accepts multiple files. The [renderer patch](../helpers/ladybird/file-target.patch) checks the page and control that opened the picker. It checks again before the host opens the copies, and again when the reply arrives. Replacing or disabling the field, changing how many files it accepts, hiding the page or changing its address cancels the selection. Test the system picker and sandbox before enabling file selection on other pages.

## Navigation

The [history tests](../crates/host/tests/web/history.rs) use the same local pages for all four engines. To avoid sharing an address before a navigation commits, Mellow reads the [active history entry](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/CanonicalTraversable.cpp#L1776-L1791). Back and Forward worked across two sites. After typing in a form, the helper reported the edit and identified the new address as part of the same document. A form submission stayed local through further URL changes. Back also worked during a response that never finished. The four Ladybird tests passed 20 times in a row.

## Space locks in the browser

The [browser smoke test](../scripts/browser-smoke.py) opened two ordinary Spaces in the same window and checked that they shared one Ladybird process and one sign-in. A passwordless isolated Space and a protected Space each had a separate sign-in. Locking each Space stopped its helper. Unlocking restored its sign-in. Turning off saved site data for the isolated Space left the ordinary profile signed in across a browser restart.

The server checked the actual cookie. The page also checked local storage, IndexedDB, Cache Storage and a service worker registration. The site used HTTPS with a [temporary certificate authority](../scripts/tests/site-certificate.sh). Ladybird also connected to two [test servers](../scripts/site_tls.py) with invalid certificates. Neither received an HTTP request. One presented a certificate for a different host. The other used an untrusted issuer. Three consecutive runs passed.

The first run failed because the saved site-data path exceeded the [Unix socket limit](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/Process.cpp#L562-L569). The helper now uses a [named profile](https://github.com/LadybirdBrowser/ladybird/blob/2be9ce865c9f1355aa58823c8edc3bc177519b55/Libraries/LibWebView/Profile.cpp#L146-L158) with a short, temporary runtime directory. It takes an exclusive lock on the saved directory and checks where Ladybird put the profile. A separate [profile test](../crates/host/tests/web/ladybird_profiles.rs) opened a store under 18 nested directories and kept its sign-in after restart.

## Before offering it in the engine menu

1. Test native input methods, video with audio and process cleanup on hardware. Repeat the scaling checks on physical monitors. Check frame delivery and power use on real pages.
2. Check browsing history, extension permissions and filter list updates on real sites. Test hardware keyboard layouts and input methods in extension pages.
3. Repeat the certificate, permission, external link and file checks in each platform’s native sandbox. Test with a registered app for the external link. For downloads, test a system save dialog, cancellation and cleanup after interruption. Confirm that a crashed or stalled renderer leaves Mellow responsive.
4. Repeat the snapshot upgrade test across an upstream security update. Test production signing for the packaged browser and its extension. Only then add a persistent engine preference with a compatible sync format for older clients.
