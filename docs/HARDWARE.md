# Check the same edit on five devices

Use an always-on machine near the devices and a fresh test directory. Keep the relay private. No account, public listener or wake service is required. The commands below run in the foreground. Stop the test with Ctrl+C in each terminal.

For a personal relay, [link five regular browser builds](PERSONAL-SYNC.md) and skip to [Run the handoff](#run-the-handoff). The synthetic lab below keeps the test keys on the host. Use it when you need reproducible profiles or the measurement controls.

## First run on real devices

1. On the private downloads page, choose **Personal builds**. Use one build for the whole run. Keep the two-device Windows and Android downloads for a separate test.
2. On the Fold, install `Mellow-Next-Personal.apk`. On Linux, extract `Mellow-Next-Linux-x64.tar.gz`. On Windows, extract `Mellow-Next-Personal-Windows.zip`. On a Mac, [build the Mac app and the iPhone app](APPLE.md) from `Mellow-Next-Apple-source.zip` and `Mellow-Next-iOS.zip`. You can [try the iPhone UI in Simulator](APPLE.md#run-the-simulator-tests) first. Use a physical iPhone for the five-device run.
3. [Connect the first browser](PERSONAL-SYNC.md#connect-the-first-browser) to a private relay. [Add the other four](PERSONAL-SYNC.md#add-a-phone-or-computer) one at a time. Use fresh profiles and a test page with no personal information.
4. [Pass a tab between all five devices](#run-the-handoff). On the iPhone, choose **Sync → Work offline**. Pass a new tab among the other devices. On the iPhone, move a different tab into a folder, give it a unique name and check that **Pending** in **Sync** is above zero. Close another tab on an online device. Choose **Reconnect** on the iPhone. Wait for **Pending** to reach zero. All five devices should show the same tab order, one copy of the renamed tab in its folder and no copy of the closed tab.
5. Repeat with a protected Space locked on one device, then with an engine that one device lacks. Unlock the Space to check its tabs. Check that the fallback left the shared engine choice unchanged.
6. [Check sidebar replies](#check-sidebar-replies). Film the gesture and the receiving sidebars together. Choose **Copy timing report** on each sender before the two-minute check ends. A reply can arrive even if the changed tab is off screen. Record the build, OS versions and network.
7. Save the [Fold](#run-the-android-checks-together) and [iPhone](APPLE.md#check-site-data-on-iphone-or-ipad) results from **Mellow Checks** separately. Those checks use local pages and temporary profiles.

## Set up the relay

On the host, install Tailscale and `jq`, then use the release `mellow-lab` and `mellow-relay` binaries from [BUILD.md](BUILD.md). A checkout build puts them in `target/release`. The Linux package keeps both next to `./Mellow-Next`. A Mac build keeps both in `Mellow Next.app/Contents/MacOS`. Sign the devices into the same tailnet and check that its access policy allows the test devices to reach the host on TCP 9443. Check `tailscale serve status` before choosing a port. Use another free port in both commands if 9443 is taken. Leave existing mappings alone.

In the first terminal, create five profiles once and start the relay. The directory must be new. For subsequent runs, use only the last command with the same database.

```sh
mkdir -p .lab &&
  name=$(tailscale status --json | jq -er '.Self.DNSName | rtrimstr(".") | select(length > 0)') &&
  target/release/mellow-lab init .lab/five "wss://${name}:9443/v1/live" 5 &&
  target/release/mellow-relay serve .lab/five/relay.sqlite 127.0.0.1:9127
```

In a second terminal, start [Tailscale Serve](https://tailscale.com/docs/reference/tailscale-cli/serve). It handles HTTPS for the tailnet and proxies to the loopback listener. Check that the name and port it prints match the endpoint in the profiles. Tailscale may ask the tailnet admin to enable HTTPS.

```sh
tailscale serve --https=9443 http://127.0.0.1:9127
```

The client accepts secure WebSockets on `/v1/live`. Plain WebSockets work only with numeric loopback addresses. The transport is independent of Tailscale, so a separate public HTTPS deployment remains possible later. The lab relay has no public deployment setup.

## Give each device its own profile

Transfer exactly one of `peer-1.mellow.json` through `peer-5.mellow.json` to each device over a private channel. Never reuse a file on another device. Each contains a device credential and the shared test key. Keep them out of source control, shared logs and screenshots. Anyone with the key can read the ordinary test data. Each protected Space requires its own password.

Start the app in its own window. On Linux launch `./Mellow-Next` from the extracted package. On Windows extract the desktop ZIP and start `mellow-desktop.exe` from that folder. On macOS open **Mellow Next.app**. The engines load from that bundle. On Android and iOS, launch Mellow Next. Open **Sync**, choose **Import device profile**, then select that device’s file. The app keeps a private copy and never merges previous local experiments into the shared stream. Import is available only in an unpaired profile. Keep the original credentials secure.

The desktop app also accepts a profile file on the command line. This mode needs the same file on each launch. Give each profile its own data directory. Without `--data`, desktop uses `~/.mellow-next`. The older `--lab` mode uses `~/.mellow-next-lab`.

```sh
target/release/mellow-desktop --data .lab/linux --profile .lab/five/peer-1.mellow.json --name Linux
```

The host can take a consistent snapshot with `target/release/mellow-relay backup .lab/five/relay.sqlite .lab/snapshot.sqlite`. Use a new destination. To test revocation, use `target/release/mellow-relay revoke .lab/five/relay.sqlite DEVICE_UUID` with the device ID from a disposable profile. Revocation blocks future relay access. It cannot erase an offline copy. Keep the active database intact. Test restores on a separate copy.

## Run the desktop engine checks

In an ordinary Space, choose **Settings → About Mellow Next → Check engines → Run checks**. [The checks](BROWSER.md#check-desktop-engines) use local pages and temporary profiles. They restart each available engine to verify which site data it keeps. Your own tabs stay open. Choose **Copy results** to keep a record of the run. On Linux and Windows, check [renderer restrictions](BUILD.md#check-renderer-restrictions) in the copied report even if every engine shows **Passed**. Then scroll and type with a real mouse wheel, keyboard and IME. The checks send input directly to the page host and can miss a problem between the physical device and the browser.

## Run the Android checks together

On the private download page, open **Personal builds** and choose **Download Mellow Checks · Debug APK**. Install the APK separately from Mellow Next. You can also [build it from source](BUILD.md#android-site-data-on-a-device).

Open **Mellow Checks → Local checks → Run four checks** and keep the app in the foreground. It checks site data, form privacy, WebView blocking and linked input in order. The checks use a local test site, temporary profiles and no sync account. If one check fails, the others still run. **Passed** requires all four checks to pass.

Tap **Copy results** for one report. Choose a check to view its details or run it again. Running one check on its own leaves the combined report unchanged. [Restart](#check-android-site-data-after-a-restart) and [uBlock Origin](#check-android-ublock-origin) need separate steps. If Mellow Checks opens on **Restart** or **uBlock Origin**, finish that check first.

## Check Android site data

To run the site data checks alone, choose **Site data → Run checks** in **Mellow Checks**.

Each engine makes 16 visits and reloads every page. The checks cover two ordinary Spaces, two isolated Spaces and one protected Space. They check cookies, local storage, IndexedDB and whether session storage stays with its tab. They also check that ordinary GeckoView tabs receive a site icon and isolated tabs do not.

- Ordinary Spaces should share site data in the same engine. Clearing one isolated Space should leave the other Spaces unchanged.
- Isolated GeckoView tabs should share site data until you lock their Space. Chromium should keep that site data after unlocking when the Space keeps site data. **Unavailable** means this System WebView cannot keep separate profiles.
- **Copy results** copies the Mellow build, Android API level, engine names, reported major versions and outcomes. If a check fails, the report includes the last visit and the reason. Keep the report with the device details. Uninstall Mellow Checks after testing to remove its local data.

## Check Android site data after a restart

1. Open **Mellow Checks → Restart → Save test data**. The app creates five test Spaces and saves cookies, local storage and IndexedDB on a local site. It uses its own test profiles. Your Mellow Next tabs stay open.
2. Choose **Close Mellow Checks**. Open it again from the launcher within 30 minutes of saving. Rotating the screen or switching apps keeps the same process alive and won’t count as a restart.
3. Choose **Check saved data**. Both ordinary Spaces should still share one sign-in per engine. Chromium should restore two separate isolated profiles and the protected profile. GeckoView should start fresh in those three Spaces. Session cookies should be gone in both engines.
4. Choose **Copy results** to keep the report. If the check stops or the site’s local port is busy, choose **Start over**. A later visit could read data written during the failed check.

## Check Android linked input

Open **Mellow Checks** and select **Linked input**. Tap **Run checks** and leave the app in the foreground. Chromium taps a button. The app shrinks both panes and restores them. Each engine must report a smaller viewport height in CSS pixels, then its original viewport size. The two engines can report different sizes. Chromium then scrolls a list to the bottom and GeckoView taps the same button. The app captures both test panes and checks the button colors. The Chromium button should be green and the GeckoView button purple. Both text fields should have the same light background. The app discards the images, then GeckoView scrolls back to the top. Both engines must reach each end of the list and report exactly two taps by the end of the check. 

The colored rows have different heights in the two panes. Each swipe starts on different rows in the two panes. The lists should reach the same end even if the labels don’t line up.

The app then chooses **Insert “Café 42”**. Both pages must receive one `beforeinput` event and one `input` event, in that order. Each field should contain the sample. Neither page should receive a tap, and neither field should take focus.

Finally, GeckoView leads again and the app taps the button a third time. Both buttons keep the same label. Only the GeckoView button has `aria-pressed="true"`, so the tap releases it there. The Chromium button is already released and must not receive the tap.

The pages and profiles belong to the checks app. **Unavailable** means this version of System WebView lacks separate profiles or isolated scripts. **Copy results** copies the Mellow build, Android API level, the two engine names and the outcome. A failure includes the step and the reason. The report excludes page titles and addresses. Switching back to **Site data** shows its own result.

## Check Android form privacy

Choose **Form privacy → Run checks** in **Mellow Checks**. GeckoView and Chromium each submit an empty form to a local site. A redirect opens a receipt. The page reloads, then changes its address without leaving the page. Both receipt addresses should stay local. The next ordinary link should update the shared tab. The check then opens the same receipt address with an ordinary link. **Back** should keep the original receipt on this device, including a later address change on that page. **Forward** should share the separate visit to the same address.

Look for **Passed** for each engine. **Unavailable** on Chromium means this version of System WebView lacks separate profiles or navigation tracking. If a check fails, choose **Copy results**. The report omits page addresses. The check reads the shared tab from its own test profile and uses no relay.

## Check Android uBlock Origin

1. Open **Mellow Checks → uBlock Origin**. Choose **Install uBlock Origin for this test**. The app downloads [Mozilla’s signed extension](https://addons.mozilla.org/en-US/firefox/addon/ublock-origin/versions/) over HTTPS. The extension can read and change ordinary test pages and update its filter lists. It runs in the separate checks app. Your browser keeps its own copy and settings.
2. Tap **Close Mellow Checks**, open it again from the launcher and tap **Check first page**. The other checks stay unavailable until the test extension is removed. You can choose **Remove test extension** to stop here.
3. Keep the app open. The first ordinary page and its service worker each try one direct request and one redirect. With the extension running, all four should be blocked. On the isolated tab and the ordinary page after removal, all four should reach the local server. An isolated tab can report that service workers are unavailable.
4. Choose **Copy results**. A missing control request or an unavailable worker on either ordinary page prevents a pass. The check reports the sample ad result separately. A filter list can block network requests while leaving the sample ad visible.

If the app stops during installation or removal, reopen it and remove the test copy before starting over. Check the popup, picker and site exceptions separately in the [engine lab](#check-blocking-and-storage-in-the-engine-lab).

In **Mellow Next**, open **Page protections** and choose **Install uBlock Origin**. Open two different test pages in ordinary Gecko tabs and split them. Switch panes from the sidebar, then open **Page protections → uBlock Origin logger** without tapping the page. Check which tab the logger shows. Use its reload button. Only that page should reload. Choose **Close uBlock Origin** and repeat with the other pane. Choose **Open uBlock Origin** and check that the popup shows the selected site. An isolated Space should offer neither **Open uBlock Origin** nor **uBlock Origin logger**.

## Check Android WebView blocking

In **Mellow Checks**, choose **WebView blocking → Run checks**. This uses the same Chromium filter as Mellow Next. The app creates an ordinary Space and an isolated Space with separate test profiles. Each page and its service worker try to fetch an ad directly and through a redirect. The app counts requests at the local test server.

A pass means both Spaces blocked all eight ad requests and the controls loaded. A missing control makes the result inconclusive. An unavailable worker prevents a pass. Use **Copy results** to see which requests got through in each Space. The report includes the WebView version when Android provides it.

[Android WebView](https://developer.android.com/reference/android/webkit/WebViewClient#shouldInterceptRequest(android.webkit.WebView,%20android.webkit.WebResourceRequest)) lets the page filter see only the first URL in a redirect chain. Expect some redirects to get through. The engine lab follows redirects itself, so it can’t show this WebView limit.

## Test the Windows build

Extract the entire ZIP into a new folder. Launch `Mellow-Next.exe` from the two-device build or `mellow-desktop.exe` from the desktop ZIP. Only the sidebar should have window controls. Drag the empty part of the top row, double-click it, hover over Maximize to check Snap Layouts and resize from each edge. Try Ctrl+T immediately after maximizing and Ctrl+L after restoring. Check Alt+Space, F11, minimizing, Alt+F4 and moving the window between monitors at different scales.

Type spaces, shifted punctuation, an AltGr character and a dead-key accent into the address field and a test form in both engines. Inspect a heading, leave the page open for several minutes and switch tabs. Launch Mellow again with an HTTP or HTTPS link. Preview should open in the existing window.

In the personal Windows build, use a test account and choose **Settings → Windows web links → Add to Default apps**. Choose **Open Default apps** and check the HTTP and HTTPS entries. The previous default should stay selected. Remove the listing before deleting or moving the test folder.

## Check the site and tab sound

Open [Field checks](TWO-DEVICE.md#check-sound-and-full-screen) in a split, or use two controlled pages with separate audio controls. Open **Page protections** on each one. Check the origin and engine. Where **Copy origin** is available, check that the clipboard omits the path, query and fragment. Choose **Mute tab** on one page and confirm the other can still play. On iPhone and iPad, check that **Suspend media** also pauses video. Switch tabs twice and check that the first page is still muted or paused on this device. The peer should have its own sound setting.

On desktop, start a video in one pane of a split and enter full screen. On another device, change the address in the other pane. Check that the video stays full screen until you press **Escape**. Then check that the other pane shows the new page.

In a protected Space, start a video with sound at low volume. Switch to full screen, then exit. On desktop, check **Ctrl+M** twice. Change the page title while it plays. On Linux, check the system mixer for the title or address. Neither should appear. Lock the Space and check that sound stops. Try unplugging headphones and switching outputs while the Space stays locked.

Test website permissions only with a [simulated camera and microphone](BUILD.md).

## Check a page with a screen reader

Use Narrator or NVDA on Windows, VoiceOver on Apple devices, Orca on Linux and TalkBack on Android. Start in an ordinary Space. On a practice page, read a heading, follow a link, move between form controls and toggle a checkbox. Check the name, role and state after each action. On desktop, press Tab to focus a control before activating it. Repeat with the other engine in a split.

Try the same page in a protected Space with made-up form data. Switch Spaces, come back and lock the Space. Check that the screen reader can no longer read the page or activate any of its controls. Record the device, engine and screen reader version with any missing labels, stale announcements or changes in focus.

## Check a practice login

Follow [Try a desktop password manager](BROWSER.md#try-a-desktop-password-manager) with a disposable test item. Compare the exact site shown in the manager and in Mellow. Return to the same window and check that each sample value reaches the intended field. Try Chromium and Gecko separately. Reload during sign-in mode, then repeat with a navigation from a second device. After each change, check that Mellow pauses typing before the new page receives any text. End sign-in mode before trying again.

On a local test page, try moving from a sign-in field into an embedded frame or a notes box. Type a made-up value. The frame or notes box should stay empty and Mellow should show **Typing paused**. Press **Escape** and type again to confirm that the field has focus. Repeat after changing the page’s zoom.

On the Fold, run the [Android Autofill check](BROWSER.md#try-android-autofill). Record the engine, Android version, provider and whether the provider identifies the exact site. Keep real logins, clipboard contents and screen recordings of the manager out of the test.

## Check file downloads

From an ordinary tab on the private test page, click the **sample snapshot**. Check the displayed origin before saving. Cancel once, then save twice to the same folder and verify that the first copy is unchanged. Check that the peer never opened the file. On Windows, try **Downloads** and a custom folder. Confirm that Windows applies its local attachment policy and refuses an unsafe save. On Android, use Gecko, cancel from the system picker, then try the same file again. On iOS, try **Save to Files…** and cancel during the transfer. Recheck in Preview and in a protected Space, where saving must be unavailable.

## Check file selection

Open **Stillwater Lake** in the two-device test and expand **Try the file picker**. Save the sample trail note. Use Gecko for the download on Android. Cancel once in the picker and once while reviewing the file. The page should show no selection. Share the sample and check that its name appears on this device only.

Repeat with the picker open and close the tab remotely. A late selection must never reach another page. Check Preview and a protected Space. Both should block file selection on platforms where Mellow Next shows the [review](BROWSER.md#share-files-with-a-site). Record the OS version on iPhone and iPad.

## Run the handoff

| Step | What to look for |
|---|---|
| Open on the Fold, move on Linux, rename on macOS, close on Windows and watch iOS. Rotate the roles. | On each edit the same name, address and position appear on all visible, unlocked peers. A remote open leaves focus alone. |
| Move a tab into a folder on the Fold. Drag another tab to the edge of a long list, then slide it between two tabs in Essentials. Repeat with **Move to… → Choose position…**. | The marker shows where the tab will go. Release to send a single move. Check the order on a second device. No page loads and no other device changes focus. |
| On the Fold or iPad, start with two tabs side by side. Drop a third below the right pane. Drag the divider down. | Both stacked tabs are visible. On the desktop, the divider between them moves and the left pane keeps its width. |
| In a three-pane split, select the left tab on the Fold or iPad. Tap the pane beside it. On desktop, resize the split, then close the tab that is selected on the Fold or iPad. | Both panes stay visible through the resize. The remaining pane stays selected after the close. Repeat with a draft on the Fold or iPad in the tab you close. The draft stays visible under **Recovered**. |
| On a second device, move the page you’re reading to another ordinary Space. Repeat with an Essential, then with a background tab. | This device switches to that Space. The page stays open with the draft and scroll position. Moving a background tab leaves the current Space alone. |
| Drag the lower tab to the right of the one above it. Type in that tab and choose **Remove tab from split**. | After the drag, those two tabs sit side by side. The tab you remove keeps its draft. The other two stay together on both devices. |
| Close one tab in a three-pane split. Choose **Reopen closed tab** on another device. Repeat, this time adjusting the remaining divider before reopening. | The first undo puts the tab back in its pane. The second reopens it separately and keeps the new divider position. |
| Take the phone offline. Remove the bottom tab from a split with two panes on the left and one on the right. Adjust the main divider on the desktop, then reconnect the phone. Repeat with the devices swapped. | Both devices show two panes with the new widths. The removed tab stays open outside the split. |
| Close all three tabs of a nested split together. Choose **Reopen closed tab** on the same device. Close the three tabs again. Reopen one tab from History, put it in a different split, then choose **Reopen closed tab**. | The first undo restores the order, orientation and divider positions. Other devices load the split only when you select a tab in it. The second undo leaves the new split alone. |
| Pick up a tab on a phone. Keep holding it while another device moves it to a new folder. Now release it. | The tab stays in the new folder on the phone. Pick it up there to move it again. |
| Disconnect the iPhone. Move a tab elsewhere and rename it on the phone. Close another tab while the phone moves it. Reconnect. | The rename and move survive. The closed tab stays closed. Pending counts drain and the sequence agrees. |
| In one window choose **Work offline** and visit two pages in one tab. Change the same tab on an online device, then choose **Resume sync**. | Both devices show the online address. The offline device can [return to its previous page](BROWSER.md#when-two-devices-change-the-same-tab) and go Back. Restoring its offline address opens a separate tab. |
| In Linux WebKit, type into two fields on a busy page. Alternate clicks, Tab and paste. Try a field inside an embedded frame and one below a dropdown. Use made-up data. | Each field gets only its own text. If Mellow asks you to click again, nothing goes into the previous field. A fresh click restores typing and pasting. |
| Type into a form that updates the address within the page. Switch the Fold between light and dark themes. Close the tab remotely. | The draft stays editable in the original Space. Reopen on either device and check that device’s last address. Neither device sends the form again. |
| Type a draft in a protected Space on the Fold. With Mellow Next in the foreground, change the theme, connect a keyboard and unfold the phone. Then switch to another app. | The draft stays editable after each change. The Space locks when the other app takes focus. |
| Set Chromium globally, Gecko for the Space and Chromium for one tab. Split it with a tab that inherits its engine, swap panes, restart and open on iOS. | The requested engines and pane order survive. WebKit on iOS leaves those preferences intact. Folding and rotation only change the local view. |
| On Windows or Android, choose WebKit for an open tab. Then switch to another installed engine and cancel while it loads. Reload and enter a new address. | The original engine handles both actions. Choosing an installed engine again retries the switch. |
| In a linked comparison, follow a link in both engines. Go back, then forward. Use the panes separately, type in one pane and try Back. On Android, check the Back gesture and each pane’s arrows. | Both panes move while input is linked and only the chosen pane when input is separate. Cancelling Back keeps the edit. Pausing input leaves both viewports the same size. |
| On a few public sites, dismiss the cookie dialog with one linked tap or click. Reload, close the comparison and open it again. On Android, type a search on the site’s home page with the on-screen keyboard and submit it. | The dialog closes in every pane and doesn’t come back. The other pane follows to the search results. |
| On Android, scroll a long page in a linked comparison with a slow drag, a fling, and a fling you stop with a tap. Let each engine lead. Then connect a mouse and use its wheel. | The other pane moves along without moving backward and ends at the same part of the page. It can lag a little behind a fling. |
| On Android, start a linked comparison with Gecko leading on a page with a cookie dialog and a search box. Accept the cookies and tap the search box at once, so the on-screen keyboard is open while the other pane still gets the cookie choice. Keep typing. Repeat with Chromium leading, and with **Mirror clicks and typing** on. | The keyboard stays open and every letter goes into the leading pane. Nothing appears in the other pane until you submit the search. |
| On Android with a physical keyboard, turn on **Mirror clicks and typing**. Tap a search box in the leading pane, type a word and press Enter. Tap the other pane’s header to make it lead, and repeat. Then use the panes separately and type in each. | While mirroring, both panes get the word, including the pane without the cursor. After a change of leader, typing goes into the new leading pane. Separate panes each take the keyboard when tapped. |
| Follow the [Lake trail comparison](TWO-DEVICE.md#try-linked-input) with each engine leading. Fold the phone during a drag. Use a mouse on the Fold and try the same controls on a desktop at 125% zoom. | Each pane receives one action at the intended control. A layout change during a drag cancels the gesture. Only the leading page records the detour and input stays linked. No test pages or input appear on the other device. |
| Check that [Keep site data after quitting](BROWSER.md#site-data-on-this-device) is on. Use a test sign-in with a persistent cookie and set an element picker rule in Gecko. Enable the setting in an isolated Space and sign in there too. Restart, open the ordinary tab and clear its site data. | The ordinary sign-in and rule survive quitting and disappear after clearing. The peer stays signed out. The isolated Space keeps its own sign-in. |
| Open **Field checks** in two ordinary Spaces and two isolated Spaces. Use the same engine throughout. Save markers in one ordinary Space and in each isolated Space. In each isolated Space, open a second tab in the same engine. Clear site data in one isolated Space. | The cookie, local storage, IndexedDB and cache storage show the same code within a Space. Check the service worker registration separately. Record any unavailable features. Ordinary Spaces share one code. Each isolated Space’s second tab shows only that Space’s code. Clearing one isolated Space leaves the other three unchanged. |
| On Android, set **Default engine** to **Platform default** and the Space engine to **Use global default**. Open a new tab in an ordinary Space. Set the global default to Gecko and open another new tab. | The first tab uses Chromium on a device with WebView profile support, otherwise GeckoView. The second uses GeckoView, and the first keeps running in its engine. Restore the original global default after testing. |
| On Android, leave all engine choices on their defaults. Open a passwordless isolated Space on a device with WebView profile support. Save **Field checks** markers, lock the Space and reopen it. Set the global default to Gecko, then open a new tab in that Space. | The original tabs use Chromium and keep the markers after locking. A service worker stops making network requests when you lock the Space. The new tab uses a private GeckoView context. Restore the original global default after testing. |
| On the Fold, choose Gecko in an isolated Space and save **Field checks** markers. Close the isolated Space’s last tab. Open **Field checks** in an ordinary Gecko tab, then in a fresh Gecko tab in the isolated Space. Repeat after locking and reopening that Space. | The ordinary tab sees only the ordinary markers. The new isolated tab shows its original markers until you lock the Space. After reopening, it starts empty. |
| Set **Clear site data automatically** to **1 day** in a saved isolated Space and **7 days** in the ordinary profile. Reopen both after one day. | Only the isolated Space is signed out. Tabs and history stay in both. On Android, use Chromium for the isolated Space. |
| In a protected Space, turn on **Keep Chromium site data after locking** on Android or **Keep site data after locking** on iOS. On Android, choose Chromium. Save **Field checks** markers, lock the Space, unlock and restart. Turn the setting off. | The test cookie survives locking and restarting, then disappears after you turn the setting off. On Android, private GeckoView tabs do not share the Chromium cookie. A locked Space’s service workers make no network requests. The paired device still has the setting off. |
| Right-click a heading in each desktop pane and choose **Inspect**. Close and reopen with F12. Switch to a third tab, then return to the split. | Each inspector selects the correct heading. Switching tabs closes the tools without opening a new tab or loading anything on a peer. |
| Type into a loaded tab. Close or navigate it remotely. Freeze or stop one desktop host while the other plays video. | Unsaved text remains available locally while the pane stays open. The other pane and the sidebar still work. |
| Create a [protected Space](BROWSER.md#test-a-protected-space) with a disposable password. Add a distinctive tab and rename the Space. | Other devices show only a numbered entry. Ordinary search, history, recently closed tabs and Essentials contain no protected records. Wrong passwords leave the Space locked. |
| Lock one device. Edit protected and ordinary tabs on another. Quit the first app and restart it. | Ordinary changes arrive independently. Unlocking the numbered Space restores its changes. Check for stale frames, site cookies, extension access and a leaked title in the OS task switcher. |
| Use the [sample snapshot](BROWSER.md#review-a-zen-snapshot). Import once, repeat after sync and inspect the saved sidebar. | No page loads during review or import. The second review skips the earlier items. The recovery copy stays on the importing device. |
| Lock during playback, edit elsewhere and unlock. Repeat after idle, backgrounding, device lock and sleep. | No old frame, media, keyboard input or protected title should escape. Record each missing lifecycle hook as a failure. |

### Check a two-file import

Download both [Zen samples](BROWSER.md#review-a-zen-snapshot) in another browser. Put the files in different folders. In Mellow Next, choose **Settings → Import from Zen** and select the snapshot. Pick the current address for the pin, choose **Add open tabs…** and cancel. Check that the address stays selected. Try again with the session file. On a fresh profile, the review should show one more tab, **Lake trail**, and exactly one split. Confirm the import. Check that the other device shows the tab without loading it. Repeat with both files selected together in the opposite order. The review should offer no new tabs.

### Check blocking and storage in the engine lab

Use `--lab` for the older desktop controls. On Android choose **Open engine lab**. On iOS choose **Open engine tests**. These controls use synthetic pages and separate test storage. For the browser itself, check the [page protection controls](BROWSER.md) on known pages with and without a site exception.

A valid run loads the control script. Compare direct, redirected and service worker requests, the cosmetic rule and the server counters. An absent control or an unavailable worker cannot prove blocking. On Linux compare **Filter off** and **Filter on**. Check first load and reload. Choose **Isolate**, then **Ordinary**. For cookies, local storage and IndexedDB, record the storage result shown on the page (**Fresh**, **Same Space**, **Crossed Spaces** or **Unavailable**). A fresh process alone cannot prove persistent profile isolation.

On Android use **Install uBO** in an ordinary GeckoView session. It downloads the signed add-on from Mozilla. Check the popup, picker, a site exception, update and removal. Isolated Gecko pages stay unavailable while the add-on can see the shared runtime. Check WebView profile support separately.

### Check sidebar replies

Start [the two-minute check](PERSONAL-SYNC.md#check-when-other-devices-draw-an-edit) on five devices in the same ordinary Space. Keep the same tab visible on every screen. Take turns renaming the tab. Check that the new name appears on the tab row in all four other sidebars. A timing reply confirms that the sidebar drew the revision number. It can arrive even if the tab row is scrolled out of view. On the device where you renamed the tab, open **Check sync timing** and wait for **4 of 4 replied**. Close the **Sidebar timing** view before another device takes its turn.

Use build `92e54d48bfe5` or later for Android sidebar timing. Earlier builds could send a timing reply while a dialog covered the sidebar. On Android, keep the Mellow Next window focused. If a dialog covers the sidebar, the reply should wait until the dialog closes. In split screen, tap the Mellow Next window to give it keyboard focus before the next edit.

Hide one sidebar. On another device, rename the tab again. On that device, open **Check sync timing** and look for **3 of 4 replied** with no **Slowest** time. Reveal that sidebar before the next edit and wait for **4 of 4 replied**. Stop the check on the device whose sidebar you just revealed. On another device, rename the tab and look for **3 of 3 replied**. Choose **Copy timing report** before the timer runs out.

### Measure what the user sees

Film the initiating touch and all eligible screens together. Start at the gesture and stop when the last eligible peer shows the matching edit. Record the frame rate, uncertainty, route, network, round-trip time, sender, slowest peer, failures and timeouts. Keep locked, hidden, suspended and offline devices in distinct runs. A receipt or frame callback cannot establish visibility. Take percentiles over the slowest peer for each edit.

Run with two devices and again with five. Use 10,000 mixed edits in each baseline run. Include direct and relayed Tailscale paths, Wi-Fi, cellular, packet loss, bursts and a slow reader. Log CPU, bytes and battery use. Also check the first visible frame when reopening a hidden sidebar.

| Test | Target |
|---|---|
| LAN | 95% within 100 ms |
| Internet with at most 150 ms round trip from each peer to the relay | 95% within 400 ms and 99% within 800 ms |
| Warm resume after 200 small missed edits | The first frame shows only local state that is safe to display. Catch up within one second in 95% of trials. |

Investigate every one-second miss. Record cold launch separately. For each run, keep the build, OS, device, engine version, presentation mode, profile, blocker, result and a description of any failure. The [local results](RESULTS.md) cover one host only.
### Score a camera recording

Use [camera-timing.py](../scripts/camera-timing.py) with Python 3 and FFmpeg including `ffprobe`, `ffplay` and the `drawtext` filter. Keep the original MP4 or MOV on the test machine. Use made-up data and record only the devices. Check the recording against a clock in the shot. Record in real time, without slow motion, speed changes or frame interpolation.

Use two to five devices and number them starting at 1. Keep each in the same position throughout the run. Make one change at a time and wait for every screen to settle before the next gesture. Set a timeout in advance and record every attempt, including failures.

```sh
python3 scripts/camera-timing.py view run.mp4
```

The viewer numbers frames from zero and plays eight per second. Press the spacebar to pause, S to step forward and Q to close. To start from a later frame, add `--first-frame 120`. Scoring uses the presentation timestamp of each frame in the original file, even when frame intervals vary.

Make a CSV file for each clip. In this example, device 1 sends the first edit. The gesture first appears in frame 43 and device 2 shows the change in frame 49.

```csv
edit,sender,gesture,1,2
1,1,43,-,49
2,2,100:102,111,-
3,1,156,-,timeout
```

- Number edits from 1 in each clip. For five devices, append `,3,4,5` to the header and add those observations to every row. Put `-` in the sender’s column.
- Mark the first frame showing the gesture and the first frame showing the whole change on each peer. Use `100:102` when frame 100 clearly lacks the change, frame 102 clearly shows it and 101 is ambiguous.
- If a change never becomes visible, enter `timeout`, `disconnected`, `suspended` or `unclear` in that peer’s column. Keep incomplete edits in the run.

```sh
python3 scripts/camera-timing.py score --edits 3 --clip run.mp4 run.csv --margin-us 2000 --events
```

Repeat `--clip` for more recordings from the same run. Give the expected total with `--edits`. Choose `--margin-us` for the combined uncertainty beyond frame timing, such as the camera’s rolling shutter. The example allows an extra 2 ms.

The report gives lower and upper bounds for the time to the last peer, in microseconds. Use `confirmed` to count edits definitely within a target. Check `possible_one_second_misses` against the recording. If an observation is missing, the upper bound for that edit is `null` and the command exits with status 1. Bad inputs exit with status 2. The viewer writes no video files. Keep recordings and notes private.
### Suggest frame numbers for repeated edits

For a fixed camera shot, `suggest` can mark when each sidebar reaches a state you recorded earlier. You still mark the initiating gesture. Use the manual method above for one-off changes.

1. Before the timed edits, record each expected result for at least three steady frames on every device. For example, open a tab, wait, then close it and wait again. Pick a reference frame at the end of each pause. Repeat the same actions for the timed run. Keep the camera and screens still.
2. Choose a small area on each device where the result will appear. For an open and close test, choose the row the test tab occupies. Keep the tab list short enough that it does not scroll. On phones and tablets, **New tab** stays in place. On desktop, **New tab** moves down as tabs are added, until the tab list fills the sidebar. Avoid pointers, moving images and the sender’s finger. Matching uses brightness, so pick a change in text or shape that is visible in grayscale.
3. Check the yellow boxes with `view`. Give each area in device order as the left edge, top edge, width and height in video pixels. Use at least 32 × 12 pixels per area. Each area must be inside the picture and separate from the others.

```sh
python3 scripts/camera-timing.py view run.mp4 --area 42 310 96 24 --area 880 285 110 28
```

Write one line per timed edit in `gestures.csv`. In this example, the tab was open on all screens in frames 15–17 and closed in frames 29–31. The first timed gesture opens it again in frame 43. The second closes it on device 2.

```csv
edit,sender,gesture,reference
1,1,43,17
2,2,94:96,31
```

```sh
python3 scripts/camera-timing.py suggest run.mp4 gestures.csv \
  --area 42 310 96 24 --area 880 285 110 28 --out review.csv
```

The tool compares each peer’s area with that peer’s area in the reference frame. It looks for three consecutive matches and marks the first of those frames. A range runs from the last clear view of the old state to the first match. Leave at least three steady frames before each gesture. Poor contrast, movement or a disappearing result can mark a peer `unclear`. The command exits with status 1 if any marks are unclear.

**Review every mark against the original recording.** Check that the entire change reached the right row. Correct any errors and keep failures in the CSV. Then run `python3 scripts/camera-timing.py score --edits 2 --clip run.mp4 review.csv --margin-us 2000 --events` and set `--margin-us` for your camera. Only `suggest` writes a file. It won’t overwrite an existing CSV.
