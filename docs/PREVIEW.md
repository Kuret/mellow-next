# Mellow Next 0.1.0 preview

This is the first preview for testing one set of tabs on Linux, Windows, macOS, Android and iPhone or iPad. Use test pages, a disposable password and a separate profile. Keep real accounts and private data out of this build.

## Before you upgrade

- **New visits sync automatically in ordinary Spaces.** As you type an address, Mellow Next can suggest a page you visited on another linked device. [Search history](BROWSER.md#search-your-history) lists repeat visits separately. Earlier visits saved only on one device stay there.
- Turn off **Remember visits** on a device to stop recording new visits there. Open tabs and changes to their addresses still sync. **Clear history** removes synced visits on this device immediately and on other linked devices when they sync. Encrypted records can remain in the relay log and backups.
- **Back up an existing relay** before upgrading. Keep its data directory and use the [matching relay and recovery tools](PERSONAL-SYNC.md#keep-a-backup). Older versions of `mellow-rescue` cannot verify or restore a backup that includes synced visits. Run `init` only for a new relay.
- Keep the same app signing key on Android and the same team and bundle identifier on iPhone or iPad. If an update fails, keep the old app installed. Removing it can erase local tabs, unsent changes and device keys.

## What to try

1. [Link two devices](PERSONAL-SYNC.md), then add the others one at a time. Open a tab on one device. The other devices should show it without loading the page or taking focus. Move it to another Space from a second device.
2. [Create a protected Space](BROWSER.md#test-a-protected-space) using test data. Its tabs sync in encrypted form. Unlock it separately on each device. Visits in protected and isolated Spaces stay on the device where you browsed.
3. In the personal Windows x64 build, press **Ctrl+E** to switch a tab between Chromium and Gecko. Both [block ads and trackers](BLOCKING.md). Some builds also include [Ladybird](LADYBIRD.md#ladybird-on-windows), an alpha with [limited blocking](LADYBIRD.md#blocking-in-ladybird). Use test accounts.

## Tested so far

The [test results](RESULTS.md) cover desktop engines, the Android test suite, the iPhone Simulator and sync sessions across devices. The Mac app now gives WebKit time to save recent cookie changes before quitting. On the iPhone Simulator, one local storage value was sometimes missing after relaunch. The app now keeps WebKit running so pending writes can finish when the last Space closes. Check [saved site data](APPLE.md#check-site-data-on-iphone-or-ipad) on your iPhone or iPad before you rely on this preview.

Use the [hardware checklist](HARDWARE.md#first-run-on-real-devices) to check a real five-device handoff, camera scanning, backgrounding and visible sync timing. The preview uses manual downloads. Production signing, store distribution and automatic updates are outside this preview.
