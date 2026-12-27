# Browser preview results

**27 December 2026 · Private test build**

The Linux package ran two live engines in one GPUI window. Five independent desktop processes also stayed in sync on the same host. A run on all five physical devices is still pending. The timing runs below cover one host. Latency on the Fold over Wi-Fi, Tailscale and cellular still needs measurement. Timing on a physical display is also untested.

[Reproduce these runs](BUILD.md) · [Run the hardware checks](HARDWARE.md)

## Browser checks

- **Linux x64** · A private Sway display ran the extracted desktop package with two browser windows and a real relay. Three runs exercised opening a remote tab without loading it, selecting it, navigating, closing and reopening, preserving unsaved input, sharing a split and mixing Chromium and Gecko. A deliberate helper failure left the original draft editable. The comparison action kept the draft visible beside a second engine rendering the same address. A restart restored the saved site icon without a page or icon request.
- **Host tests** · Twenty-eight local Chromium and Gecko tests passed with the extracted Linux helpers, including a separate native Chromium DevTools test. They cover input, dropdowns, navigation, POST privacy, blocked downloads, link handling, scaling and filtering. Gecko showed a working uBlock Origin popup, blocked an ad request and hid a test element on first load. The site exception disabled those protections. The signed extension’s picker hid a selected element across a reload. Its logger showed the blocked script after a reload. A redirect while the dashboard was open updated the page address once. Two simultaneous Gecko windows kept their own sizes, scale factors and input targets. After a static page settled, the renderer sent no duplicate frame during the 900 ms idle sample. Delayed changes still appeared.
- **Developer tools** · On Linux, choosing **Inspect** on a heading selected it in both engines’ developer tools. Chromium opened its native DevTools window. Gecko docked its toolbox in the page pane. Both Gecko rendering paths passed checks for keyboard input, switching panels, resizing, changing scale and reopening. The Firefox debug log reports a missing DevToolsProcess actor on teardown. Repeated open and close tests still passed.
- **Windows x64** · The linked desktop executable contains all 16 compiled DirectX shaders. The two-device ZIP includes the matching CEF bootstrap, renderer DLL, Gecko build and signed uBlock Origin package. Under Wine, all 28 local engine tests passed with the Windows helpers extracted from the ZIP. These tests exposed two launch failures. Chromium rejected a mix of signed and unsigned runtime files. Gecko inherited a nonblocking socket and disconnected after launch. The package now checks every vendor binary against the same minimal CEF distribution, and the Gecko connection uses blocking reads.
- **Android** · The ARM64 APK for the two-device test passed signature verification. All 67 JVM tests passed. Robolectric exercised the Compose sidebar at narrow, wide and short landscape sizes. View lifetime, failed engine switching and recovery tests used controlled renderers. The protected Activity tests exercised creation, rejection of a wrong password, returning to the foreground and closing on loss of foreground control. Only the earlier sync build has a reported Windows and Android device run. The new APK needs real GeckoView, System WebView, extension and Fold checks.
- **Apple** · The shared session and Swift state tests ran on Linux, including an offline handoff with Kotlin and a relay. The Swift files parsed and the project structure and Rust targets passed their checks. Xcode compilation, signing and on-device rendering still need a Mac.
- **Import and recovery** · The Linux browser tests used a synthetic Zen snapshot, selected a pin address and repeated the review on a peer. A separate 10,000-tab run selected the last tab and checked its icon on screen. The incoming-link test checked that cookies and local storage stay with the disposable Preview and that a form result cannot become a new shared tab.
- **Device storage** · An isolated Linux Secret Service test reopened a profile after restarting the keyring and left the saved file intact when the key was missing. All 41 Windows session tests passed under Wine, including DPAPI round trips and migration. The Android tests exercised GCM and the native callback with an in-memory test key. The Rust Keychain code passed compile checks for macOS and iOS. Each platform still needs a real device check.
- **Unresponsive pages** · A long script in each engine stopped the page from responding while the browser process still replied. In a separate Linux test, suspending the helper hid just that pane. The adjacent pane received a navigation from the other window. When the helper resumed, the draft was still editable and keystrokes entered during the warning did not reach it. A confirmed restart loaded only the saved address. Process cleanup tests on Linux and under Wine checked that a child process could not outlive its helper after cleanup.
- **Isolated Spaces** · Two Linux windows switched between ordinary and isolated tabs. A peer closed the isolated tab while its author worked in another Space. The author returned to an editable copy. The test checked for stray page requests, cookies and sidebar icons. Android JVM and Swift tests covered the same draft recovery and separate storage identifiers. WebView, GeckoView and WebKit storage still need device tests.
- **Temporary profiles** · Two Linux windows tested sign-ins in both engines. Ordinary Spaces shared a session within an engine. The other device, the other engine and an isolated Space did not have that sign-in. A full restart cleared it. A uBlock Origin picker rule applied to existing and newly opened Gecko tabs in the same profile. A tab in another profile still displayed the element.
- **Address moves** · Both desktop engines moved an address from an ordinary Space to an isolated one and back. Cancelling left the original tab open. After confirmation the new tab stayed unloaded and the original form was still editable. Android and Swift state tests covered both directions and refused a local form result. Rust tests simulated an interruption before and after the destination write and verified that repeated attempts created only one copy.
- **Protected Spaces** · Two desktop clients tested a password mismatch, a wrong password, an explicit lock and closing on focus loss. A protected page came back without the previous cookie after unlock. The ordinary sidebar continued to sync. Separate tests exercised delivery of 95 encrypted edits while locked, blocked access with the ordinary key, cancellation during a password check, restart and device revocation. A restarted phone client received a new encrypted edit while locked, then sent its own pending edit after unlock. The Linux tests played a muted video from a local canvas in each engine, suspended the page helper and locked the Space. The private window disappeared, the helper exited and the ordinary window stayed usable. Physical sleep, device lock and screenshot protection are unverified.

The desktop preview transfers rendered pixels through local helpers. Chromium uses CEF off-screen paint buffers. Linux Gecko uses shared memory from a private Wayland compositor. A separate headless path, used by the Windows build, captures viewport snapshots. Gecko input still uses a synthetic keyboard. Hardware acceleration, sustained video performance, accessibility and release security remain open.

## Original sync lab timing

Every percentile uses the slowest other peer for each edit, with nearest-rank percentiles across those edits. The resume row times the returning client. All times are in milliseconds. Use the rows separately because the clocks stop at different points.

| Test | Clients | Samples | Median | p95 | p99 | Worst | ≥1 s |
|---|---:|---:|---:|---:|---:|---:|---:|
| Visible sidebar, open and close | 2 | 10,000 | 36.997 | 59.077 | 60.319 | 69.766 | 0 |
| Visible sidebar, open and close | 5 | 10,000 | 44.631 | 48.320 | 64.866 | 93.365 | 0 |
| Mixed edits to peer model | 2 | 10,000 | 1.019 | 1.604 | 3.131 | 8.107 | 0 |
| Mixed edits to peer model | 5 | 10,000 | 1.206 | 2.004 | 4.238 | 8.702 | 0 |
| Mixed edits with up to 150 ms simulated round trip | 5 | 1,000 | 136.910 | 150.057 | 153.011 | 162.264 | 0 |
| Mixed edits with packet loss to peer model | 5 | 1,000 | 97.230 | 108.884 | 401.184 | 699.741 | 0 |
| Visible sidebar, open and close, with packet loss | 5 | 400 | 124.741 | 140.606 | 411.651 | 443.997 | 0 |
| Visible sidebar, open and close, with packet loss and clock skew | 5 | 400 | 125.006 | 141.204 | 219.039 | 426.251 | 0 |
| Warm resume after 200 missed edits | 5 | 20 | 6.053 | 7.672 | 7.718 | 7.718 | 0 |
| Concurrent writers, 1,000 tabs per run | 5 | 10,000 | 98.923 | 261.027 | 286.826 | 307.653 | 0 |
| Concurrent writers, 5,000 tabs per run | 5 | 50,000 | 472.910 | 580.348 | 611.960 | 663.110 | 0 |

**Visible sidebar** · Real GPUI windows ran in private Sway sessions with software rendering. Each process had a separate profile. A virtual keyboard opened and closed tabs, rotating the sender after each pair. The clock starts in the sender’s keyboard handler. It stops after reading the first compositor capture that shows the correct edit marker and tab row state on the slowest peer. This includes capture overhead. It excludes physical input, monitor scanout and panel response. Frame callbacks identify edits only.

The table combines complete batches. Two further runs ended with a termination signal after 1,908 and 1,752 samples. Their partial traces contained no timeouts. They are separate from the complete batches. The display checks used 536 CPU seconds for two windows and 1,026 for five, including the compositor, capture tools and test harness. The two-window and five-window display checks ran concurrently on one Linux machine with a Ryzen 9 7945HX3D.

**Mixed edits** · One process ran independent clients against a real WebSocket relay and file-backed SQLite databases. Each run included open, close, move, rename, navigation, engine selection, nested folders and split layouts. A trace records the local save, relay commit and published peer state. Each 10,000-edit run stored 3,578,510 bytes of sealed payloads. The delayed test passed 4,223,648 bytes through its TCP proxy across all peers in both directions. The proxy added jitter and queueing. It did not simulate packet loss or TLS. Resume ends when the returning model catches up.

**Packet loss and clock skew** · In separate Linux network namespaces, netem added 45 ms delay with 5 ms jitter and 0.4% random packet loss on loopback. The kernel dropped 58 packets in the model run and 24 in each display run. In the last run, alternate clients had clocks seven days ahead of or behind the relay. The same edits appeared in order in every window. These short trials test recovery. They cannot establish typical internet latency or the effect of clock skew on performance.

**Bursts** · Five writers added tabs to one folder from a common start. Each tab’s time ends at the first observed peer snapshot that includes its sequence. That time is an upper bound. All ten runs of each size converged in relay order. The entire 5,000-tab operation took a median of 968 ms. Two runs exceeded a second, with a worst case of 1,032 ms. The longest wait after the final local save was 547 ms. These measurements exclude rendering a 5,000-row list.

## Failure and recovery

The seeded five-client run (`20261226`) converged after 10,000 edits across 481 rounds. It dropped 4,988 receipts, delivered 16,356 duplicates, rejected 2,405 gaps and retained 669 conflicts for recovery. Every client ended with the same shared state and an empty pending queue.

The Rust workspace passed 167 tests. Sixteen Python tests covered packaging and trace tools. Six JavaScript tests covered the Android navigation extension. Three additional display tests launch real engines separately. The suite covers concurrent reconnects, a stalled subscriber, malformed batches, missing outbox rows, duplicate receipts, abrupt process exit on either side of a commit, SQLite disk-full errors, locked replay, backup rollback, a different relay history at the same sequence and revocation. A missing log prefix stops replay. The lab retains the full log and local checkpoints. It has no production checkpoint distribution, log pruning, re-enrollment or automatic repair of old backups. Ordering uses relay sequence numbers. Clock changes on physical devices are still untested.

## Windows interface under Wine

A separate test build of the GPUI window ran under Wine 11 on a private X11 display. It used the older DirectWrite font lookup API, skipped unsupported Direct Manipulation touch input and ran with DirectComposition disabled. The downloadable ZIP uses unmodified GPUI.

The test window displayed Chromium beside Gecko, opened Chromium DevTools on the selected heading and handled dragging, minimize, maximize, restore, full screen and Alt+F4. Typing in both engines confirmed a fix for doubled spaces in Gecko. Ctrl+T and Ctrl+L worked immediately after restoring the window. Idle Chromium helpers stopped twice in longer runs. The Wine error `0xc06d007f` points to a delayed import of [DeriveAppContainerSidFromAppContainerName](https://learn.microsoft.com/en-us/windows/win32/api/userenv/nf-userenv-deriveappcontainersidfromappcontainername), which was missing from Wine’s `userenv.dll`. The sidebar stayed usable and **Try again** loaded the page. The Preview listener could not start under Wine. Native Windows testing is still needed for those cases, international input, touch, graphics, the sandbox and protected Spaces.

## Windows and Android sync check

Before the [two-device test](TWO-DEVICE.md), a Windows x64 client under Wine exchanged six edits with the Android app’s Kotlin bindings on a Linux JVM. Both clients used secure WebSockets through Tailscale Serve on the same host. The test used a dedicated relay and simulated Tailscale device identities. The Windows client opened a tab. The Android client renamed it. Windows opened a second tab and Android added a third while offline. After Android reconnected, Windows created a split and Android closed one tab in the split. Both clients agreed on the remaining two tabs and final edit ID after restart.

This checked the shared sync code and enrollment flow. The owner subsequently confirmed the original Windows and Android sync test worked. The new browser builds need their own hardware run, including timing filmed on both screens.

## Original engine lab evidence

| System and device | Engine and presentation | Profile and blocker | Result |
|---|---|---|---|
| Linux x64, private Sway output | Firefox 162.0.2 via a private Wayland compositor | Disposable ordinary profile with full signed uBlock Origin 1.78.2 and managed test rules | Passed cold load and reload, direct and redirected requests, cosmetic hiding and service worker checks. Popup, picker, updates and exceptions need interactive checks. |
| Linux x64, same host | CEF 158.0.7, Chromium 158, off-screen rendering | Separate temporary profiles with the built-in test filter on and off | Passed control requests, filtering, redirect and worker checks, video, pointer input, typing and resize. |
| Linux x64, same host | Chromium and Gecko in one GPUI window | Independent page sessions | Verified the extracted package, separate counters and text, cross-window edits and lock during playback. Also checked freeze, pane swaps and preserving a local copy after remote close. |
| Windows x64, cross-built | GPUI with 16 compiled DirectX shaders and a CEF bootstrap | Temporary CEF profiles, built-in test filter | ZIP integrity and CEF imports were checked. The Windows CLI completed 150 edits with five clients under Wine. The original lab window stopped at DirectX and Direct Manipulation initialization under Wine. See [Windows interface under Wine](#windows-interface-under-wine) above. |
| macOS ARM64, cross-checked | GPUI and CEF helper source | Temporary CEF profile, built-in test filter | Rust desktop and helper type checks passed with staged headers and generated shader sources. The app still needs a native build and run. Gecko and WKWebView desktop adapters remain open. |
| Android ARM64 and x86-64, build host only | Compose, GeckoView 162 and Android System WebView | Gecko context IDs, optional signed uBO and WebView profiles with a test filter | Debug APK built and signature verified. Ten JVM tests passed. Lint reported seven warnings and no errors. Device UI, profile isolation, extension behavior and folding remain untested. |
| iOS ARM64, build host only | SwiftUI, UIKit and WKWebView | Named data stores and WebKit content rules | Rust static library built. Swift sources parsed and the Xcode project structure was checked. Native build, signing and device behavior remain untested. |

Two Kotlin sessions and a Swift peer used the generated bindings and the same relay on Linux. They reconciled offline edits, changed a split and observed a remote close. This verifies interoperability of those calls. It does not exercise Compose or SwiftUI.

## Limits of the original engine lab

- A Firefox page initially loaded before uBO was ready. The managed test now waits for a rule to take effect on a harmless local page. Chromium initially missed service worker requests. The request context now filters those too. Keep the unfiltered controls in future runs.
- The original lab filters match the synthetic test routes. They have no general-purpose ad or tracker lists. Only the Linux Firefox test has demonstrated full uBO so far.
- Linux uses shared-memory Wayland buffers and CPU copies for this experiment. GPU buffer sharing, Hyprland, mixed display scales, IME, accessibility, sustained frame pacing and independent sandbox verification remain open. A passing test on one desktop does not settle the shell choice.
- The app simulates locking with a key stored in the test profile. Engine storage, app-switcher snapshots, crash recovery of typed text, background workers and password recovery still need dedicated checks. Keep personal data out of the lab.
