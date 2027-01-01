# Test sync on Windows and Android

You need a Windows x64 PC and an ARM64 Android phone. You can manage the Linux host entirely over SSH. It serves the downloads and runs the relay. Use synthetic data only. The apps use [device storage](BROWSER.md#saved-device-credentials) to protect saved credentials. The host still holds the ordinary test keys.

For your own relay and device approvals, use the [personal sync guide](PERSONAL-SYNC.md) with the regular browser builds. The two-device test below uses a separate data directory and test keys on the host.

## Join a running test

1. Connect the PC and phone to Tailscale using the same account as the host. Open the private HTTPS page on both devices. Use the same test link for both downloads.
2. On Windows, extract the **whole ZIP** to a new folder. Run `Mellow-Next.exe` from that folder and leave the other folders next to it. Choose **Join sync test** in the sidebar and confirm. The build is unsigned.
3. On Android, install the ARM64 debug APK and choose **Join test**. Swipe from the edge or tap the edge handle to reveal the sidebar.
4. Check that the private page shows both devices connected. Copy the **Stillwater Lake** link from that page into Mellow Next on the PC. The phone should show the tab without loading it. Tap it to load the page. On the PC, change that tab’s address to **Marble Ridge**. The phone should follow automatically. Return to **Stillwater Lake** for the next test.
5. On the PC press **Ctrl+E** and choose **Compare with Gecko**. Drag the divider. Try selecting each pane on the phone and folding the screen. The PC should keep the same proportions. On the phone, hold a tab and choose **Rendering engine** to set an override.
6. Type a test draft on the PC. Close that tab on the phone. Check that the draft stays available on the PC. Then choose **Work offline** on the phone, edit on both devices and tap **Reconnect**. Look for both edits after a restart.
7. Choose the current Space name in the sidebar, then **New isolated Space → Set password…**. Use a disposable password and open a test page. Switch to an ordinary Space and back. The protected tab should stay open in the same window. Choose **Lock Space**. Its icon should disappear. Check that the ordinary sidebar, history and Finder still have no entry for that test page. Unlock the numbered Space on the other device. See [Test a protected Space](BROWSER.md#test-a-protected-space) before trying this with a draft.
8. Download the sample Zen snapshot from the private page and [review the import](BROWSER.md#review-a-zen-snapshot). Verify folder order, pane sizes and the pin address. Review the same file on the second device after sync catches up. It should add nothing new to the ordinary sidebar. Then use **Review in a protected Space** and try the locked **Field itinerary**. Check that the ordinary sidebars stay unchanged.

The private page shows connections and the latest edit committed in the ordinary stream. It can show that a protected Space was created. Edits inside the Space have their own sequence. Look at the apps themselves for the visible result. To [measure latency](HARDWARE.md), film both screens together.

The first PC and first phone to join keep their slots for the rest of the test. The browser keeps each trial in a separate directory under `%USERPROFILE%\.mellow-next\trials`. Each Android test build gets its own application ID. If joining fails, open the private page on that device and retry from the same installation. Clearing app data, reinstalling or changing devices can leave a slot tied to the previous installation. Use a fresh test in that case.

## Time a rename

On both devices, open an ordinary Space and choose **Sync → Check sync timing → Start 2-minute check**. Leave both sidebars open. On the PC, select a tab, press **F2** and change the name. Once the new name appears on the phone, open **Check sync timing** again on the PC. Look for **1 of 1 replied**. Close the **Sidebar timing** view on the PC and repeat in the other direction.

The [reading](PERSONAL-SYNC.md#check-when-other-devices-draw-an-edit) includes the return trip. A hidden sidebar waits to reply. To save several readings, choose **Copy timing report** before the check ends. Each device can copy its own last 32 local edits, including any without replies.

## Resolve two offline edits

1. Open a test tab on the PC and wait for it to appear on the phone. On the phone, choose **Sync → Work offline**. Hold the tab, choose **Rename** and call it *Morning walk*.
2. On the PC, select the same tab, press **F2** and name it *Lake walk*. Wait for the PC to finish syncing.
3. On the phone, choose **Reconnect**. Both devices should show *Lake walk*. In that Space, open **Sync → Review conflicts** on the phone. Check that you can see both names.
4. Choose **Use my change**. Both sidebars should now show *Morning walk*. Repeat the test with different names, then choose **Keep current**. Both sidebars should keep the PC’s name.

You can also [review competing moves and changes to a split](BROWSER.md#when-two-devices-change-the-same-tab). Try renaming the tab again on the PC while both names are on screen. Check that the phone shows the newer name or asks you to reopen the review before applying a choice.

## Check sound and full screen

Open **Field checks** from the private page. Use **Compare with Gecko** or **Compare with Chromium** to show the page in a split. Play the video and use its full-screen button. The sidebar and both panes should disappear. Leave full screen and check that the split returns.

At low volume, play the low tone in one pane and the high tone in the other. In **Page protections**, choose **Mute tab** in one pane. You should still hear the other tone. On Windows, **Ctrl+M** mutes or unmutes the active tab. Each tone ends after 20 seconds. Repeat inside a protected Space and lock it during playback. Both tones should stop.

## Try linked input

Open **Lake trail** from the download page in an ordinary Space. On the PC press **Ctrl+E**, choose **Compare with linked input…** and select **Lead with Gecko**. On Android, press and hold the tab, choose **Tab engine**, then **Compare with linked input…** and **Lead with Gecko**. The [comparison controls](BROWSER.md#compare-with-linked-input) operate on this device only.

The other pane only follows at first. Scroll to the middle of the trail list. After scrolling stops, check that both panes highlight the same stop. The percentages can differ. At the bottom of the page, follow **More field checks**. Both panes should open it. Go **Back**.

Now choose **Mirror clicks and typing** and confirm it. Nothing on this page is submitted or saved, so a wrong click is harmless. Choose **Pass**. Each counter should read **1 pick**. Try the daylight slider and keep the pointer on it. Select Chromium to lead and try again. Choose [**Insert “Café 42”**](BROWSER.md#try-the-same-sample-text), then tap or click the empty **Trail note** field. Check that the same text appears once in each pane.

Finally, try the ferry or bridge button. The labels differ between engines. Look for an orange ring in the leading pane. Only the leading pane should record a choice. After a few seconds, the other pane should show **Left out: no match**. Choose **Pass** again. Only the leading pane should count it. The other device should still have only the original tab.

On the PC, choose [**Compare pixels**](BROWSER.md#compare-pixels). Look for both positions of **Pass** in orange. Press **Space** to see the original frames. Change the reference by selecting an engine in the sidebar. Press **Escape** to return to the live pages. The comparison should still say **Mirroring clicks and typing**.

## Prepare a new test over SSH

Skip this section if you already have a link. Use a private, untagged Tailscale host with HTTPS enabled, `jq` and the [Android and Windows cross-build tools](BUILD.md). Check `tailscale serve status` and pick an unused port. Run these commands from the repository root on Linux. Use a fresh directory for each test. Keep older builds on their own streams.

```sh
set -e
umask 077
port=9444
root="$PWD/.lab/browser-preview"
mkdir -p "$PWD/.lab"
mkdir "$root" "$root/files"
name=$(tailscale status --json | jq -er '.Self.DNSName | rtrimstr(".") | select(length > 0)')
cargo build --locked --release -p mellow-lab
cp target/release/mellow-lab "$root/"
"$root/mellow-lab" init "$root/peers" "wss://${name}:$port/v1/live" 2
jq -er '.endpoint + "#" + .binding.stream.scope' "$root/peers/peer-1.mellow.json" > "$root/target"
```

The `target` file contains the endpoint and test ID. Keep the `peers` directory on the host. It contains credentials, the encryption key and the relay database. Both builds must use the same test ID. The environment assignments below apply only to the build commands.

```sh
MELLOW_TRIAL="$(cat "$root/target")" android/gradlew -p android \
  --project-cache-dir "$PWD/android/.gradle/trial" :app:assembleDebug
cp android/app/build/pair/outputs/apk/debug/app-debug.apk "$root/files/Mellow-Next.apk"
MELLOW_DIST="$root/files" MELLOW_TRIAL="$(cat "$root/target")" scripts/windows-cross.sh
(cd "$root/files" && sha256sum Mellow-Next.apk Mellow-Next-Windows.zip > SHA256SUMS)
setsid nohup "$PWD/scripts/serve-trial.sh" "$root" "$port" >"$root/server.log" 2>&1 < /dev/null &
```

Find the HTTPS link in `server.log`. The host checks the Tailscale account on every request. It also checks the Tailscale device and OS when an app joins or connects. The Unix socket relies on [Tailscale Serve](https://tailscale.com/docs/features/tailscale-serve) for identity headers. Keep the socket in the private directory.

To stop the test from the project root, run the command below. It removes the temporary HTTPS mapping and keeps the profiles and database. To resume, set `root` and `port` to the same values and repeat only the `setsid` command.

```sh
kill -- -"$(cat .lab/browser-preview/server.pid)"
```
## Offer personal builds

To use local tabs or [your own relay](PERSONAL-SYNC.md), choose **Personal builds** on the private download page. The Windows ZIP contains `mellow-desktop.exe`. Android uses a separate application ID from the trial. Neither build joins the two-device test.

The link appears only when the host has all four personal packages. To add them, build the regular Windows ZIP and Android APK without `MELLOW_TRIAL`, plus the [Linux desktop and relay archives](BUILD.md). Keep the personal Windows ZIP separate from the trial ZIP. With `aapt2`, `apksigner` and Python 3 on `PATH`, run this before starting the trial server.

```sh
scripts/prepare-personal.sh "$root" target/dist/Mellow-Next-Windows.zip \
    android/app/build/outputs/apk/debug/app-debug.apk target/dist
```

To offer the separate [Mellow Checks app](HARDWARE.md#check-android-site-data), [build it](BUILD.md#android-site-data-on-a-device) and insert `--android-checks android/app/build/checks/outputs/apk/debug/app-debug.apk` before `"$root"`. Include the option on later runs too. Restart the trial server the first time you add a new download.

The script checks the packages and publishes the files with SHA-256 checksums in `files/personal`. Repeat the command to replace the downloads together. Replacement uses GNU `mv --exchange` on the same filesystem.
