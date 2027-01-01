# Check a signed release

The private preview uses manual downloads. It has no production release keys or update service. Keep test builds away from personal accounts. The checks below use disposable keys and local test data. They do not change the installed browser, the personal relay or the Windows and Android trial.

## In a configured desktop build

From an ordinary Space, open **Settings → Browser updates** or type `> browser updates` in Finder. Choose **Check for updates**. This fetches signed metadata and does not download the package. Check the build number and size, then choose **Download build** followed by the build number if you want the file.

Mellow Next verifies the release again before downloading. **Cancel** removes the partial file. After verification, choose **Show in folder** to find the archive in Downloads. **Copy SHA-256** copies the SHA-256 digest from the signed release. A later check can verify an existing copy without downloading it again. A different file with the same name stays untouched.

Close the browser before trying the new build. Extract it to a new folder. Back up test profiles first and use a copy to test the upgrade. Opening a profile in a newer engine can change the profile. Keep the old binary and a profile backup taken before the upgrade. The updater never opens the archive, runs an installer or replaces the running browser.

Before opening saved site data, desktop Gecko checks `compatibility.ini`. The Chromium helper records its release in `Mellow Chromium Version` before startup and also reads Chrome’s `Last Version` when present. Each check applies to one engine in one profile. If the recorded version is newer or the file is unreadable, the browser leaves the store closed. Earlier previews lack this check and may have left no version record.

## In a configured Android build

In an ordinary Space, open **Settings → Browser updates**. Choose **Check for updates** to fetch signed metadata. Check the build number and size. Choose **Download build** followed by the build number. Mellow Next checks the release again and saves the file in the app’s private cache. **Cancel** or closing the menu discards the download.

Mellow Next rejects [test-only APKs](https://developer.android.com/guide/topics/manifest/application-element#testOnly) and checks the package name, [version code](https://developer.android.com/studio/publish/versioning), SDK requirements and native libraries. The [current signing certificates](https://developer.android.com/reference/android/content/pm/SigningInfo#getApkContentsSigners()) must match the installed app’s certificates. A change of signer, including a planned rotation, requires separate review.

After verification, choose **Save APK…** and select a new file. Mellow Next checks the digest again as it writes. If you decide to update, open that file in your files app and review the Android installer prompt. Mellow Next cannot install the update for you.

## On a Linux relay host

Use `mellow-relay-update status` to see the installed package, channel and build. It works offline. If the output ends with `manual`, use a fresh command from the original trusted download page. The private preview works this way.

In a standalone package built with a release channel, run `mellow-relay-update check`. The command checks the signed metadata and shows the build, size and SHA-256 checksum. It won’t download the archive until you run `install` or `download` with that build number. Run the following commands as the user who installed the tools. Replace `42` with the build you just checked.

```sh
mellow-relay-update check
mellow-relay-update install 42
```

Take a [relay backup](PERSONAL-SYNC.md#keep-a-backup) before installing. The install command works only with tools installed by the one-line installer. It verifies the archive, checks the build number and channel inside it, then switches all four commands to the new release. The previous files stay under `.mellow-next-relay` in the installation directory. A running relay keeps using the old executable until you restart it. Never run `init` again to upgrade.

If you unpacked the tools yourself, use `mellow-relay-update download 42 .` to save a verified archive in the current folder. Extract it into a fresh directory. An existing file with the same name stops the download.

For Docker, use `mellow-relay-update check --docker` followed by `mellow-relay-update download 42 . --docker`. This checks the latest image for the host’s CPU. The command has no access to the Docker daemon. It can’t tell which image is running and won’t load the new image or replace a container.

Keep `$XDG_STATE_HOME/mellow-next/relay-updates` between checks. The default is `~/.local/state/mellow-next/relay-updates`. The command keeps separate records for the Linux archive and the Docker image. If the release changes, check again before approving the new build.

## Watch for engine updates

The [engine update workflow](../.github/workflows/engine-updates.yml) runs every day at 05:23 UTC. It reads the pinned versions from the files that build the engines and compares them with upstream. It never changes a pin or starts a build.

| Engine | Compared with |
|---|---|
| Chromium | The newest stable CEF build on the [extended branch](#which-chromium-to-follow) we follow, Chrome’s release posts and the `cef` crate |
| uBlock Origin scriptlet library | Stable uBlock Origin releases and their security advisories, against the release in [`pin.json`](../resources/ublock/pin.json). Until GeckoView on Android uses the built-in blocker, also the signed uBlock Origin add-on that the app installs there |
| Gecko and GeckoView | Firefox releases, Mozilla’s Maven repository and the security advisories |
| Ladybird | Official Windows releases and the security advisories. For the Ladybird lab, the age of the pinned commit |
| WebKitGTK | Stable releases and security advisories, against the [minimum version](BUILD.md#webkitgtk-on-linux) |

Android System WebView and WKWebView are updated on the device, outside Mellow Next. They appear only in the report, as `system`.

| Class | Meaning |
|---|---|
| `current` | Every pin is at or beyond the newest stable version. |
| `routine` | A newer version exists. Upstream lists no security fixes. |
| `security` | A newer version fixes security issues. |
| `urgent` | Upstream reports that one of the fixed bugs was exploited in the wild, or an advisory has critical impact or severity. |
| `unknown` | The script couldn’t read a pin or an upstream source. This never counts as up to date. |

### Why uBlock Origin is still watched

Mellow Next has a built-in blocker, but the filter lists call scriptlets and replacement files by name. Those come from uBlock Origin and ship as a [separate library](../resources/ublock/SOURCE.md) in every package. A new release can add or fix some of them, and the lists start to rely on those changes soon after. A newer release without security fixes opens a `routine` issue. Security advisories for uBlock Origin raise the class in the same way as for Ladybird.

### Which Chromium to follow

CEF follows every other Chromium milestone. From Chromium 152 on, every fourth milestone is an [extended branch](https://chromiumembedded.github.io/cef/branches_and_building) with about eight weeks of security fixes: 156, 160, 164 and so on. The CEF branches in between get no fixes once the next CEF branch is out. Mellow Next follows the extended branches only.

- The target is the newest stable CEF build on that branch that exists for Linux, Windows and both Mac processors. The engine update issue says whether the `cef` crate supports it. Beta builds don’t count.
- Chrome milestones that CEF skips, such as 159 and 161, are reported as not applicable. They never open an issue by themselves.
- If Chrome fixes an exploited bug and our branch has no fix yet, the update is `urgent`. It stays `urgent` until our pin contains the fix.
- Two weeks before Chrome plans to release the next extended milestone, a `routine` update asks you to prepare the [move to the new branch](BUILD.md#move-to-a-new-cef).

The Ladybird lab follows the master branch. It is `routine` once the pinned commit is more than 30 days old.

Chrome’s release posts often list bugs rated Critical. Those updates stay in the `security` class unless a bug was exploited. The issue shows how many there are.

Each engine that is behind gets one issue, labeled `engine-update` and with its class, and assigned to the repository owner. GitHub notifies the owner by email and in the mobile app, depending on their notification settings. The issue lists the pins, the upstream advisories and the builds to run, with the place and command for each. A new target version, a new class or a change in CEF support adds a comment. The workflow closes the issue when the pins catch up. If you close an issue yourself, it stays closed until the target version, class or CEF support changes. For WebKitGTK, only `security` and `urgent` updates open an issue, because distributions ship the engine. The step there is to raise the minimum version.

If any engine is `unknown`, the run fails after it has updated the other issues. An existing issue for that engine stays as it is. GitHub reports a failed scheduled run to [the person who last changed its schedule](https://docs.github.com/en/actions/concepts/workflows-and-actions/notifications-for-workflow-runs).

To run the check by hand, open **Actions → Watch for engine updates → Run workflow**. Select **Show the report without changing any issue** for a dry run. You can also do a dry run locally with Python 3.11 or newer. It needs no token. Only the workflow changes issues.

```sh
python3 scripts/engine_updates.py --dry-run --repo Kuret/mellow-next
```

To silence an engine, set its `notify` value to `never` in [engine_updates.json](../scripts/engine_updates.json). The value is the lowest class that opens an issue, so `security` also covers `urgent`. The engine stays in the report. If its open issue falls below that class, the next run closes it. For Ladybird for Windows, only `urgent` updates open an issue. Ladybird releases several times a week and most releases list security fixes, so a lower `notify` value would open an issue almost every time. The same file holds the build steps. Update them when a build command changes.

GitHub [disables scheduled workflows](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/disable-and-enable-workflows) in a public repository after 60 days without activity. Turn the workflow on again from its page under **Actions**.

## Rehearse locally

Use Linux with Python 3.11 or newer, OpenSSL and the [desktop build tools](BUILD.md#desktop). Build the verifier and install [tuftool](https://github.com/awslabs/tough/blob/develop/tuftool/README.md) with its lockfile. The [TUF client](../crates/update/src/lib.rs) uses tough 0.24.1. Check [upstream advisories](https://aws.amazon.com/security/security-bulletins/2026-019-aws/) before changing either pin.

```sh
cargo install --locked --no-default-features --version 0.17.1 tuftool
cargo build --locked --release -p mellow-update
cargo test --locked -p mellow-update
python3 -B scripts/test-updates.py
```

This creates two sets of signing keys and a temporary HTTPS server. The first root requires two root signatures and two signatures for the targets role. Snapshot and timestamp each have a separate key. The second root rotates all four roles. The test checks the required signatures, expiry, rotation, rejection of redirects and older builds, and recovery after an interrupted download. Pass `--package PATH` once per real archive to verify complete downloads too. APK checks need `apksigner` and `aapt2` on the path.

### Check a relay upgrade

On x64 Linux, run `python3 -B scripts/test-relay-update.py`. Add `--static` to use the [musl build](BUILD.md#package-the-personal-relay). Add `--arm-runner /path/to/qemu-aarch64-static` to run the ARM64 command under QEMU. It checks and downloads test packages for both Linux and Docker. The test rotates a temporary signing root and checks a running relay before and after the switch. It also checks failed downloads and an incorrect build label. Run this separately from packaging. If the test stops before cleanup, rebuild the tools without the release settings.

### Check the desktop menu

Use the [private display tools](BUILD.md#reproduce-the-checks). Run this separately from packaging. It compiles a desktop binary with temporary trust settings, checks the menu on a disposable Wayland display and rebuilds the normal binary on exit. If interrupted during the build, repeat the normal desktop build before packaging.

```sh
python3 -B scripts/test-browser-update.py \
  --package "$PWD/target/dist/Mellow-Next-Linux-x64.tar.gz" \
  --screenshots "$PWD/target/update-checks"
```

Without `--package`, the test builds a small archive. The test confirms that opening the menu sends no request and that each action needs approval. It pauses a transfer, cancels it, starts again and compares the saved file with the original. It then asks the desktop to recheck the same build.

### Check a stable Linux release

Use the [Linux desktop build tools](BUILD.md#desktop) and the [private display tools](BUILD.md#reproduce-the-checks). Leave `MELLOW_TRIAL` and the four release variables unset. To check the portable build, set `MELLOW_LINUX_COMPAT_ROOT` to the unpacked root described in [Build for Debian 12](BUILD.md#build-for-debian-12). Run the test separately from packaging.

```sh
cargo build --locked --release -p mellow-update
python3 -B scripts/test-linux-stable.py --screenshots "$PWD/target/linux-release-checks"
```

The [test](../scripts/test-linux-stable.py) makes two builds with temporary release keys and a local HTTPS mirror. Build 1 checks for updates, cancels the first download and verifies the second. It compares the saved archive with the original, extracts it and starts build 2 in a fresh profile. That copy checks the same mirror without downloading the package again. The test restores the normal desktop build on exit.

The portable build runs offline. It gets read-only access to the public update root, release URL, channel and build number. The directory containing the root stays outside the build environment.

### Check the Android menu

Use the [Android build tools](BUILD.md#mobile) with `apksigner`, `aapt2` and `zipalign` on your path. Run this separately from other Android builds. Keep the four release variables and `MELLOW_TRIAL` unset.

```sh
python3 -B scripts/test-android-update.py --screenshots "$PWD/target/update-checks"
```

The test builds two debug APKs with a disposable release channel and verifies their signatures. It runs the Compose menu in Robolectric against a temporary HTTPS mirror. It cancels the first transfer, retries and compares the saved file with the signed APK. Robolectric supplies the package records and the file picker. The desktop JVM loads the native verifier built for the host. A device test still needs to check Android’s package manager, network trust, files app and installer.

### Check a stable Android release

Use the [Android build tools](BUILD.md#mobile), `keytool`, `apksigner`, `aapt2`, `apkanalyzer`, `zipalign` and `llvm-objdump`. Run the test separately from other Android builds. It uses a temporary keystore, fresh update keys and a URL on a `.invalid` host. It never uploads or installs the APK.

```sh
cargo build --locked --release -p mellow-update
python3 -B scripts/test-android-stable.py
```

The [test](../scripts/test-android-stable.py) signs both a release build and a debug build with the same temporary Android key. It checks that the release tool rejects a missing fingerprint, a different signer, a debug APK and a different public root. It then verifies the signed release with the matching certificate and root. Discard these test builds. They can’t update an installation that uses your regular signing key.

### Check a stable Windows release

On x64 Linux, use the [Windows cross-build setup](BUILD.md#windows-and-macos), OpenSSL and [osslsigncode](https://github.com/mtrojnar/osslsigncode) 2.9. Leave `MELLOW_TRIAL` and the four release variables unset. Run this separately from other Windows builds.

```sh
cargo build --locked --release -p mellow-update
python3 -B scripts/test-windows-stable.py
```

The [test](../scripts/test-windows-stable.py) makes a fresh Windows build, creates disposable signing keys and starts a local [timestamp service](https://docs.openssl.org/3.5/man1/openssl-ts/). It uses the same staging and release checks as a real build. It signs with osslsigncode on Linux. It leaves the system trust store alone and never installs or publishes a package.

Before a release, sign the files on Windows with SignTool and the intended certificate. Check both engines on native Windows and confirm that the sandboxed Chromium helper starts.

### Check both engine upgrades

Use the personal Linux package with Chromium and Gecko. Install bubblewrap with working user namespaces. Allow disk space for a second Gecko source tree, both versions of Chromium and temporary profiles. The [older Gecko fixture](../scripts/tests/prior_gecko.py) uses the [Mozilla 162.0.1 archives](https://archive.mozilla.org/pub/firefox/releases/162.0.1/) in a separate build directory. The [CEF fixture](../scripts/tests/release_patch.py) checks a pinned SHA-256 before extracting the [earlier Chromium client](https://cef-builds.spotifycdn.com/index.html). Neither older runtime belongs in a release.

```sh
python3 -B scripts/tests/prior_gecko.py
curl --fail --location --proto '=https' --proto-redir '=https' \
  --output target/upgrade-fixture/cef-158.0.6.tar.bz2 \
  'https://cef-builds.spotifycdn.com/cef_binary_158.0.6%2Bg23f1736%2Bchromium-158.0.8127.89_linux64_client.tar.bz2'
python3 -B scripts/test-browser-update.py \
  --package "$PWD/target/dist/Mellow-Next-Linux-x64.tar.gz" \
  --prior-cef "$PWD/target/upgrade-fixture/cef-158.0.6.tar.bz2" --prior-gecko
```

This runs the previous engines and the engines from the verified download in a network namespace with only loopback. The [test](../crates/host/tests/web/patch.rs) checks the engine versions reported at runtime. It saves a cookie, local storage, IndexedDB, a cache entry and a service worker in one profile. It opens that profile with the newer engine, checks that the saved data survived and confirms that session storage is empty. It then tries the older engine on that profile. The test fails if the test server receives a request or the newer engine can no longer read the saved data. A second profile starts clean and keeps its data when the first is erased. Update the version pairs with each new engine pin.

The package has one Chromium, in `cef`. `--prior-cef` saves a profile with the earlier Chromium and opens it with the one in the package. The signing tool rejects a package with two Chromium runtimes.

### Check profiles from published builds

Extract the earlier Linux package and the new one. Install the [display tools](BUILD.md#reproduce-the-checks). Set `MELLOW_BIN` to the new `Mellow-Next` directory and pass the earlier one to the [profile check](../scripts/profile-upgrade-smoke.py):

```sh
export MELLOW_BIN=/path/to/new/Mellow-Next
python3 scripts/profile-upgrade-smoke.py /path/to/earlier/Mellow-Next
```

The earlier browser saves a cookie, local storage, IndexedDB, a cache entry and a service worker in a temporary data folder. The new one has to find all of them after two launches. The check also goes back to the earlier browser and updates again. It confirms that no profile folder is renamed and that uBlock Origin from an earlier build doesn’t start. If the earlier package has both `cef` and `cef-ubo`, it repeats this for a Space that used either engine or both.

One history is out of scope. The development build `b701bbdd` of 1 January 2027, which was never published, stored new site data as SQLite. If such a profile goes back to a published build, that build drops local storage and IndexedDB. A later version can’t recover them, and newer local storage in that profile stays hidden behind the old file. This is not a regression. Published builds never put both formats of local storage in one profile.

Run it before every release and after every [move to a new CEF](BUILD.md#move-to-a-new-cef). Chromium can change how it stores site data and drop the old files when it opens a profile.

### Check the offline Ladybird lab

Use the [Linux lab build tools](LADYBIRD.md#run-the-experiment), GNU binutils, zstd and the [standalone Linux lab](LADYBIRD.md#build-the-standalone-linux-lab) requirements. Keep `MELLOW_BIN` set to the extracted Linux `Mellow-Next` directory. Build the [release verifier](#rehearse-locally) first. Allow space for two Ladybird source trees and their build files.

```sh
scripts/ladybird-lab.sh --previous
scripts/ladybird-lab.sh --snapshot
scripts/ladybird-package.sh
python3 -B scripts/test-updates.py --ladybird-upgrade \
  --package "$PWD/target/dist/ladybird/Mellow-Ladybird-Linux-x64.tar.zst"
```

The offline lab uses a separate preview repository. Before signing, the [release check](../scripts/release_ladybird.py) verifies the file list and checksums, including the filter lists, the scriptlet library, the launcher and the source revisions. `test-updates.py --ladybird-upgrade` signs the archive with temporary keys and downloads it from a local HTTPS server. The [upgrade check](../scripts/tests/ladybird-upgrade.sh) then checks the build IDs of LibWeb, the renderer and the helper against the new build. It also checks that LibWeb changed.

It then runs the [linked input checks](../scripts/ladybird-site-smoke.py) from the extracted download. The comparison window uses temporary profiles throughout. It no longer opens a profile from the previous snapshot, because that part relied on uBlock Origin, which the lab no longer uses.

An earlier version did open a profile from the previous snapshot. On x86-64 Linux, the upgrade from [28 December](https://github.com/LadybirdBrowser/ladybird/tree/2be9ce865c9f1355aa58823c8edc3bc177519b55) to [29 December](https://github.com/LadybirdBrowser/ladybird/tree/ebac2eb1103983c7835847bcf6be3c62067b50bb) kept the cookie, local storage, IndexedDB, Cache Storage, service worker registration and filter rules. The separate profile had none of them. These were two source snapshots. Until the lab has a new profile check, test an upgrade by hand when upstream publishes a security update.

## Prepare a channel

Before signing a Linux or Windows browser archive, the [release tool](../scripts/release_gecko.py) checks that the Gecko helper has Mellow’s own blocker built in and nothing left of the former uBlock Origin add-on. It also checks Mac packages that include Gecko. If the blocker is missing or from another build, rebuild the helper and package the browser again.

Use a separate release directory for each channel. Configure desktop and direct Android distributions **at build time** with all four variables below. Leave them all unset for ordinary local builds. Trial builds reject a release configuration.

| Variable | Value |
|---|---|
| `MELLOW_RELEASE_ROOT` | Absolute path to trusted, signed public TUF root metadata |
| `MELLOW_RELEASE_URL` | HTTPS directory ending in `/` without credentials, query or fragment |
| `MELLOW_RELEASE_CHANNEL` | `preview` or `stable` |
| `MELLOW_RELEASE_BUILD` | Positive build number of this package |

For Android, the build number sets `versionCode` and must be between 1 and 2,100,000,000. The release builder rejects a mismatch between the release build number and the APK manifest. Choose a number above the last published Android build and above any local or paired build installed on a phone, because those use the commit count as `versionCode` and Android refuses an update with a lower one. The configured debug output goes to `android/app/build/channel/outputs/apk/debug/app-debug.apk`. Keep test keys and builds out of production. Direct updates use the Mozilla root certificates bundled with the Android verifier. Local and paired test builds omit the updater library.

The [HTTPS client](../crates/update/src/transport.rs) requires TLS 1.3, rejects redirects and has no access to the browser’s cookies or sync credentials. It accepts only the configured release directory. The server sees the client address, request times and file names. The [TUF roles](https://theupdateframework.io/docs/metadata/) separate who can authorize packages from who can publish a fresh timestamp. Keep private keys off the mirror. Distribute the initial root through an independently trusted build. Never take it from an unverified download or a sync message.

Linux archives can include the [Gecko audio build](BUILD.md#linux-page-audio). For both the desktop browser and the separate Ladybird lab, the [release check](../scripts/release_gecko.py) matches the build stamp to the packaged library and the patch to the source tree. It also checks for the cubeb license. Run the audio checks before signing.

The [release builder](../scripts/update-repository.py) accepts [known personal packages](../crates/update/products.json). Build and verify each package first, including its platform signature where applicable. Use the same build number for the set. Run the following example from the repository root with a private staging directory, an existing test root and the signing keys for the release roles. Keep the root signing keys offline.

```sh
scripts/update-repository.py --root "$KEYS/root.json" \
  --key "$KEYS/targets-0.der" --key "$KEYS/targets-1.der" \
  --key "$KEYS/snapshot-0.der" --key "$KEYS/timestamp-0.der" \
  --package "$PWD/target/dist/Mellow-Next-Linux-x64.tar.gz" \
  --channel preview --build 42 --revision 120 --out "$STAGING/preview-120"
```

Increase the revision on every publication, including renewals. A build number always refers to the same bytes. A new root needs signatures from the old and new root keys. Pass `--previous-metadata` with the earlier metadata directory to retain every intermediate root. The builder checks the chain before it creates the output directory.

Publish verified targets and versioned metadata first. Publish `metadata/timestamp.json` last. Keep earlier roots, versioned metadata and their targets available during the transition. The timestamp expires after 48 hours, snapshot after seven days and targets after 28 days. Renew before expiry. The builder never uploads files. See [TUF security](https://theupdateframework.io/docs/security/) for the threats this covers. Test keys on one host do not demonstrate independent custody or platform approval.

### Sign the Android APK for direct distribution

Use the [app signing key](https://developer.android.com/studio/publish/app-signing) for your direct installs. Keep its certificate fingerprint in a separate trusted record. You can read the SHA-256 fingerprint with `keytool -list -v -keystore "$STORE" -alias "$ALIAS"`. Don’t take it from an APK you’re about to check.

Set the four [release variables](#prepare-a-channel) and choose `stable`. Use an empty, private staging directory. Set `STORE` to your keystore path, `ALIAS` to the app key alias and `STAGE` to the staging directory. [apksigner](https://developer.android.com/tools/apksigner) prompts for the password.

```sh
android/gradlew -p android :app:assembleRelease
unsigned=android/app/build/channel/outputs/apk/release/app-release-unsigned.apk
zipalign -c -P 16 4 "$unsigned"
apksigner sign --ks "$STORE" --ks-key-alias "$ALIAS" \
  --out "$STAGE/Mellow-Next-Personal.apk" "$unsigned"
```

Add `--android-cert-sha256 "$FINGERPRINT"` to the [release command](#prepare-a-channel) with `--channel stable` and `--package "$STAGE/Mellow-Next-Personal.apk"`. Use the same build number and public root file as the APK. The check accepts the fingerprint with or without colons.

Before signing the update metadata, the [release tool](../scripts/release_android.py) verifies the APK signature and certificate, the release channel, and the public root in each native updater. It rejects debug, test-only and split APKs. It checks the APK and each native library for [16 KB alignment](https://developer.android.com/guide/practices/page-sizes) on ARM64 and x86-64. Test the upgrade over the previous release on hardware before publishing.

### Sign the Windows ZIP

Set the four [release variables](#prepare-a-channel), choose `stable` and build a [Windows ZIP](BUILD.md#windows-and-macos) with Chromium and Gecko. Leave `MELLOW_WITH_LADYBIRD` unset. Stable signing excludes Ladybird. On the build host, record the SHA-256 digest of `Mellow-Next-Windows.zip`. Keep the digest with the trusted release records, separate from the ZIP.

On Windows, use a private NTFS staging directory and the Windows SDK [SignTool](https://learn.microsoft.com/en-us/windows/win32/seccrypto/signtool). Your code signing certificate must be available in the current user’s Personal store. Export **only the public certificate** as a DER file. Set `$Certificate` to that file and `$SignTool` to the full path of `signtool.exe`. Supply the original ZIP digest in `$Digest`, the public update root in `$Root` and the HTTPS address of your RFC 3161 service in `$Timestamp`.

```powershell
python scripts/sign-windows.py --archive .\Mellow-Next-Windows.zip `
  --sha256 $Digest --root $Root --build 42 --signtool $SignTool `
  --certificate $Certificate --timestamp $Timestamp --out .\staging
(Get-FileHash -Algorithm SHA256 $Certificate).Hash
```

The script writes `Mellow-Next-Personal-Windows.zip` in the output directory. The last command prints the SHA-256 fingerprint of the public certificate.

Use the same build number throughout. The [signing script](../scripts/sign-windows.py) checks the ZIP digest, update settings, file list, CEF helper and the [recorded digests](../helpers/cef/sdk.json) of the CEF files before signing copies of ten files. It leaves the Microsoft D3D compiler and Mozilla’s binaries intact. The [CEF bootstrap](https://github.com/chromiumembedded/cef/blob/89004482e7003e635a6178275ac8c294c1512103/libcef_dll/bootstrap/bootstrap_win.cc#L163-L187) checks that `mellowcef.exe`, `mellowcef.dll` and `chrome_elf.dll` share a primary signer. SignTool selects the certificate by thumbprint and uses SHA-256 for the file digest and the timestamp digest.

On the Linux release host, use [osslsigncode](https://github.com/mtrojnar/osslsigncode) 2.9. Set `FINGERPRINT` to the SHA-256 fingerprint of the trusted public certificate and `ROOTS` to a PEM file with the trusted code signing and timestamp roots. Add these arguments to the [release command](#prepare-a-channel) and select `--channel stable`.

```sh
--package "$STAGING/Mellow-Next-Personal-Windows.zip" \
--windows-cert-sha256 "$FINGERPRINT" --windows-ca "$ROOTS"
```

The [release check](../scripts/release_windows.py) requires a single verified signature from that certificate and a verified SHA-256 timestamp on each of the twelve files. It also checks the vendor binaries, the build number, channel and exact public update root before signing the update metadata.

### Sign the Mac app

Use a Mac with Xcode, Python 3.11 or newer and a [Developer ID Application certificate](https://developer.apple.com/help/account/certificates/create-developer-id-certificates). Set all four [release variables](#prepare-a-channel), select `stable` and build a fresh [Mac app with both engines](APPLE.md#mac) for one architecture. Set `APP` to the full path of `Mellow Next.app`, `STAGE` to a new private directory, `TEAM` to the ten-character Team ID and `IDENTITY` to the full Developer ID Application signing identity from Keychain.

```sh
python3 scripts/sign-macos.py prepare --app "$APP" --stage "$STAGE" \
  --identity "$IDENTITY" --team "$TEAM" --root "$MELLOW_RELEASE_ROOT" \
  --build "$MELLOW_RELEASE_BUILD"
```

The [signing script](../scripts/sign-macos.py) works on a copy. It checks the build, update root and architecture, then [signs nested code first](https://developer.apple.com/documentation/xcode/creating-distribution-signed-code-for-the-mac) with the hardened runtime and secure timestamps. The [Chromium renderer and GPU helpers](https://github.com/chromiumembedded/cef/blob/89004482e7003e635a6178275ac8c294c1512103/docs/code_signing.md#choose-entitlements) and four Gecko processes receive the JIT entitlement. The browser shell receives no extra entitlements. Each signature must match the [Developer ID requirement](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements) for your team.

The script leaves `For-notarization.zip` in the staging directory. It does not submit the archive. When the build is approved for external submission, [send that ZIP to Apple](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution) with `xcrun notarytool` and a Keychain profile. Keep the staged app unchanged. Once Apple accepts the submission, run the following command on the signing Mac.

```sh
python3 scripts/sign-macos.py finish --stage "$STAGE" --team "$TEAM" \
  --root "$MELLOW_RELEASE_ROOT" --build "$MELLOW_RELEASE_BUILD"
```

This attaches Apple’s ticket, creates the release ZIP and extracts a fresh copy. The script rechecks the signatures, validates the ticket and runs `syspolicy_check distribution` on that copy. Record the printed SHA-256 digest in the trusted release records, separate from the ZIP. Test startup, both sandboxes and both engines on the target Mac.

On the [release host](#prepare-a-channel), use the final ZIP with `--channel stable`. Pass the recorded digest with `--macos-arm64-sha256` for Apple Silicon or `--macos-x64-sha256` for Intel. The release host checks the digest, architecture, build and update root. Only the Mac performs Apple’s trust checks. Keep the local ad hoc builds for testing.

### Verify an archive from the command line

Use `mellow-update` on a trusted machine for desktop, Android or relay packages. Keep the same state directory between runs. Change `--repository "$STAGING/preview-120"` to `--url "$MELLOW_RELEASE_URL"` to check an HTTPS mirror.

```sh
verify_mellow_release() {
  target/release/mellow-update --root "$KEYS/root.json" \
    --repository "$STAGING/preview-120" --product linux-x64 --channel preview \
    --installed 41 --state "$HOME/.local/state/mellow-release-test" "$@"
}
verify_mellow_release check
```

A check prints `null` when the installed build is current or JSON with the available build, size and digest. After reviewing it, set `SHA256` to the returned digest and run `verify_mellow_release download --build 42 --sha256 "$SHA256" --out "$HOME/Downloads"`. The destination folder must already exist. Installation, platform signing, Apple distribution and approval of the real signing keys are separate release steps.
