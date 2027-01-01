# Full uBlock Origin on Chromium

Mellow Next has one Chromium engine. On Windows x64 and Linux x64 it runs the [official uBlock Origin 1.78.2 Chromium package](https://github.com/gorhill/uBlock/releases/tag/1.78.2) on a [patched Chromium runtime](../helpers/cef/experimental/ublock-origin.patch), in the `cef-ubo` folder of the package. There is nothing to turn on. Choose the shield to open uBlock Origin or its logger. See [uBlock Origin in Chromium](BROWSER.md#ublock-origin-in-chromium) for how it behaves in Spaces and what happens to sign-ins from earlier builds.

| Build | Chromium runtime | Blocker |
|---|---|---|
| Windows x64 and Linux x64 packages | Patched, in `cef-ubo` | uBlock Origin |
| Preview and protected Spaces that keep no site data, in those packages | The same runtime | Mellow’s built-in blocker |
| Linux source tree without a patched build | Stock CEF from `target/cef` | Mellow’s built-in blocker |
| macOS | Stock CEF in the app bundle | Mellow’s built-in blocker |
| macOS with [your own build of the patched runtime](#build-the-mac-package), not tested yet | Patched, in the app bundle | uBlock Origin |
| Android | Android System WebView | Mellow’s page filter |

A package never contains two Chromium runtimes. The [host](../crates/host/src/lib.rs) picks the runtime once. If the patched one is configured and its files are missing or damaged, pages show an error. They don’t open in another Chromium runtime.

A [linked comparison](BROWSER.md#compare-with-linked-input) opens its Chromium pane in the same profile as your other Chromium tabs in that Space, with the same sign-ins and filter settings. In any protected Space, the pane stays in memory and uses the built-in blocker.

## Pages that stay in memory

Chromium doesn’t load unpacked extensions into an off-the-record profile, so uBlock Origin always needs a profile folder. If a Space without a password keeps no site data, Mellow makes a private folder for the session under `temporary-sites` in the browser’s data folder. The site data is on disk there until you quit, or until you lock an isolated Space. Then Mellow deletes the folder. After a crash it stays until the next launch, which [deletes it](../crates/host/src/pipe/temporary.rs) before any page opens.

Preview and protected Spaces that keep no site data stay in memory. Their cookies and cache never reach the disk. They run the same helper with the extension off, an in-memory profile and the built-in blocker. That mode refuses to open a saved profile. A protected Space with **Keep site data after quitting** already has its own folder, so it runs uBlock Origin there. Its filter settings stay in that folder and go when you clear the Space’s site data.

The [disk check](../crates/host/tests/web/chromium_ubo.rs) opens the same page in an ordinary session, a protected Space without saved site data and Preview. It waits until the ordinary session’s address shows up in a file, then searches the temporary folder for the other two.

## One profile per Space

Earlier builds kept stock Chromium in a `chromium` folder and the uBlock Origin engine in `chromium-ubo`. [Each Space now has one Chromium profile](../crates/sites/src/lib.rs).

- If only one folder has a profile, Mellow uses it and leaves its name alone.
- If both do, Mellow uses the folder Chromium wrote to last and records the choice in `chromium.choice`. It never merges them.
- The other folder stays as it is until you clear that Space’s site data, which removes both. If you go back to an older build, it still finds both folders.

A synced tab that asked for **Chromium + uBO** now reads as Chromium. Older clients already read it that way.

## What other browsers do

| Browser | How it runs Manifest V2 |
|---|---|
| Brave 1.101.68 | [Settings offers a short list](https://github.com/brave/brave-core/blob/v1.101.68/browser/ui/webui/settings/brave_extensions_manifest_v2_handler.cc#L49-L80) that includes uBO. [The runtime change](https://github.com/brave/brave-core/blob/v1.101.68/chromium_src/extensions/browser/manifest_v2_handler.cc#L7-L11) applies more broadly. |
| ungoogled-chromium 159.0.8154.112-1 | [Keeps MV2 extensions working](https://github.com/ungoogled-software/ungoogled-chromium/blob/159.0.8154.112-1/patches/core/ungoogled-chromium/extensions-manifestv2.patch#L31-L44) across the browser. |
| Helium 0.23.4.1 | [Installs a component](https://github.com/imputnet/helium/blob/0.23.4/patches/helium/core/ublock-install-as-component.patch) built from a [pinned uBO fork](https://github.com/imputnet/helium/blob/0.23.4/deps.ini#L17-L23). |
| Ardia 0.2.53 | Builds its own Chromium with a [pinned fork](https://github.com/ardia-browser/ardia/blob/v0.2.53/packages/ardiacore/scripts/ubo.sh#L3-L11) and documents [first-load timing and profile setup](https://github.com/ardia-browser/ardia/blob/v0.2.53/scripts/linux/linux-port.md#L2028-L2063). Source review only. |

We ran the first three browsers headless on Linux in a private network namespace. Brave and ungoogled-chromium loaded the upstream ZIP as an unpacked extension. Helium used its bundled blocker. Each opened a local page immediately in a fresh profile, then another after startup. On the first page, all three fetched the test ad script and displayed the ad slot. On the second, all three blocked the script and hid the slot. The control script ran every time. This tested that particular startup sequence. Existing profiles, normal browser launches and other sites may behave differently.

## How Mellow starts a tab

1. The [build](../helpers/cef/experimental/build.py) applies CEF’s patches to Chromium 158.0.8127.108, then applies the [Mellow patch](../helpers/cef/experimental/ublock-origin.patch). That patch allows a specific unpacked MV2 package at a fixed path and handles the extension’s first-install reload. It preserves Chromium’s host permission checks and lets uBO target a windowless CEF tab by ID.
2. At launch the helper [checks the installed files](../helpers/cef/src/ubo/package.rs) against a pinned digest. In every mode, it refuses to open pages with a damaged extension or an incompatible CEF library. The extension runs without component privileges. The built-in blocker stays off for these tabs.
3. Before opening the requested site, the helper [tests a page in memory](../helpers/cef/src/ubo/canary.rs). A normal script must run, an ad script must be blocked and a cosmetic rule must hide an element. If the check never passes, the helper stops after 15 seconds. The check runs once per profile process. Rules that disable filtering on the test page can also prevent startup.
4. After the check passes, the helper watches the verified background page and its process. If either goes away, the helper stops accepting requests and closes the profile’s live tabs. A retry starts a new helper and repeats the check. Requests a site has already received can’t be recalled.

Across 48 fresh launches, split evenly between temporary and saved profiles, the first site request arrived 1.72–1.99 seconds after starting the helper. All 48 pages passed all three checks. Three processes ran at a time on one Linux host. The helper now proceeds as soon as the control script runs, the test ad stays blocked and the slot disappears.

## Build the Linux package

Use the [Linux desktop dependencies](BUILD.md#desktop), Python 3.11 or newer, Git, GNU tar, patch, Ninja, jq and bubblewrap. Use an unprivileged account with user namespaces enabled. Allow ample disk space for both source and object files. The Chromium source archive alone is over 4 GB. Run from the repository root.

```sh
cargo build --locked --release -p mellow-desktop -p mellow-lab -p mellow-relay
scripts/desktop-lab.sh true
python3 helpers/cef/experimental/build.py --jobs 12
python3 helpers/cef/experimental/bundle.py
helpers/cef/experimental/check.sh
```

Reduce `--jobs` if memory is tight. Add `--prepare-only` to stop after preparing the source and checking the build graph. Repeat the build command to resume an interrupted compile. For a different work directory, pass the same `--work` path to both Python scripts. The [staging script](../helpers/cef/experimental/bundle.py) accepts `--archive` for a local copy of the official ZIP and `--destination` for a new bundle directory. It verifies the ZIP before extracting it. If you change the destination, set `MELLOW_CEF_UBO` to the absolute path of the new helper before running the checks.

The [offline tests](../crates/host/tests/web/chromium_ubo.rs) cover the first page, site exceptions, the popup, logger, dashboard, element picker, a saved picker rule, rejection of a modified extension, pages that stay in memory and a profile saved by stock Chromium. The [editor test](../crates/host/tests/web/partitions.rs) types a cosmetic rule in **My filters** and applies it. After restarting, the element stays hidden in that profile and visible in a fresh one. The tests also check that a linked comparison uses the Chromium profile of its Space. A dedicated helper for one page refuses an existing profile, an inspector or a probe.

The [filter list test](../crates/host/tests/web/filter_list.rs) imports a list in the dashboard and refreshes it through a redirect to a second local server. The first run exposed a bug. With the dashboard open, [CEF’s request context](https://github.com/chromiumembedded/cef/blob/89004482e7003e635a6178275ac8c294c1512103/libcef/browser/net_service/resource_request_handler_wrapper.cc#L1233-L1256) sent uBlock Origin’s background downloads through the dashboard’s resource checks. Mellow rejected even the extension’s own list updates. The helper now accepts [background requests](../helpers/cef/src/worker.rs) from the verified extension for HTTP or HTTPS lists. The request must be a GET with no body, no attached CEF browser or frame and no credentials in the address. The same check applies after redirection. The dashboard itself still loads only bundled content and local images.

For four more checks, set `MELLOW_GECKO` to the absolute path of Mellow’s Gecko helper before running `check.sh`. The same list update runs in Gecko. Chromium and Gecko replay the same actions and pause on a mismatch. Each engine also applies a [dynamic rule](https://github.com/gorhill/uBlock/wiki/Dashboard:-My-rules). The test enables advanced mode in the dashboard and commits a block on one site. A second site can still load the script. The rule survives a restart and has no effect in a separate profile.

Four [failure tests](../crates/host/tests/web/blocker_exit.rs) cover a renderer crash and a reload from the extension dashboard. Each runs in a temporary profile and a saved profile, with two pages open. Both pages must stop, no further script request may reach the server and a retry must pass the startup check. The tests use private PID and network namespaces. The archive excludes the test helper.

An interrupted reload can leave a saved profile waiting for Chromium to finish reloading the extension. At the next launch, Mellow asks Chromium to finish the reload only if `DISABLE_RELOAD` is the verified package’s only disable reason. Chromium still decides whether to enable it.

To build the Linux desktop archive with this runtime, run the following.

```sh
MELLOW_CHROMIUM_UBO_WORK="$PWD/target/cef-ubo" scripts/linux-package.sh
```

Without that variable, the script packages stock CEF with the built-in blocker for development. The release checks reject such a package. Set `MELLOW_CHROMIUM_UBO_ARCHIVE` to the absolute path of a local copy of the upstream ZIP to reuse it. Test the extracted archive with `MELLOW_BIN` set to its `Mellow-Next` directory and `python3 scripts/browser-smoke.py --packaged-ubo` on a [private display](BUILD.md#reproduce-the-checks). See the [signed update rehearsal](UPDATES.md#check-both-engine-upgrades) for the download test.

[desktop-lab.sh](../scripts/desktop-lab.sh) uses `target/cef-ubo/bundle` when it exists. For a demo from the source build, run `scripts/desktop-lab.sh target/release/mellow-lab demo 2`. Set `MELLOW_CEF_UBO=` to run stock Chromium instead.

This build gives its copy of uBlock Origin a stable ID, so a saved rule follows the profile when you move the app. Older source builds used a path-based ID. Export any rules from those builds before upgrading. On Linux, the helper needs a [pidfd](https://man7.org/linux/man-pages/man2/pidfd_open.2.html) to monitor uBlock Origin’s background renderer. If the operating system denies pidfd access, the startup check fails.

For a saved profile test, run `python3 scripts/browser-smoke.py --device-sites` with the same `MELLOW_BIN`. The test opens the uBlock Origin logger in a passwordless isolated Space. It checks which profile each Space used, restarts the browser and verifies that clearing site data in the isolated Space leaves the ordinary sign-in intact.

## Build the Windows package

To build the package on x64 Linux, follow the [Windows build instructions](BUILD.md#windows-and-macos). You also need Git, patch, GNU tar, Ninja, ripgrep, LLVM tools, Python 3.11 or newer and room for the Chromium sources and object files. Run as an unprivileged user. The [toolchain script](../helpers/cef/experimental/windows_toolchain.py) uses [xwin](https://github.com/Jake-Shadle/xwin) for Microsoft’s Windows SDK and C++ libraries. Review the license before accepting it. For an unattended build, add `--accept-license` only if you agree.

```sh
python3 helpers/cef/experimental/windows.py --jobs 8
MELLOW_WINDOWS_UBO_WORK="$PWD/target/cef-ubo" scripts/windows-cross.sh
python3 scripts/windows-smoke.py target/dist/Mellow-Next-Windows.zip --x11 --ubo
python3 scripts/windows-ui.py target/dist/Mellow-Next-Windows.zip --ubo
```

Add `--prepare-only` to the first command to check the toolchain and build graph. Repeat the command without that flag to start or resume the build. To reuse a local extension archive, set `MELLOW_UBO_EXTENSION` to the path of the original Chromium ZIP. The [packager](../scripts/windows-ubo.py) checks the patched library, helper and extension.

The [signing script](../scripts/sign-windows.py) only accepts the runtime that we tested. After a new runtime build passes the checks above, record it and commit the result.

```sh
python3 scripts/windows-ubo.py target/dist/Mellow-Next-Windows.zip > scripts/windows-chromium.sha256
```

The [host tests](../crates/host/tests/web/chromium_ubo.rs) exercise the packaged Windows helper under Wine. To check a profile saved by stock Chromium, build a second ZIP without `MELLOW_WINDOWS_UBO_WORK` in another `MELLOW_DIST` directory. Add `--stock-profile` and the path of that ZIP. The window check opens the logger, switches to Gecko and back, and expects the first sign-in. Both use local test pages.

## Test the Windows helper with stock CEF

This check verifies that a helper for full uBlock Origin refuses to load a page with the standard runtime.

On Linux, use the [Windows build tools](BUILD.md#windows-and-macos), Wine and Xvfb. Start with a development ZIP built from this checkout without `MELLOW_WINDOWS_UBO_WORK`, and the official [uBlock Origin 1.78.2 Chromium ZIP](https://github.com/gorhill/uBlock/releases/tag/1.78.2). Set `UBO_ZIP` to the path of that extension ZIP.

```sh
scripts/windows-cross.sh --ubo-fixture
python3 -B scripts/windows-smoke.py target/dist/Mellow-Next-Windows.zip --x11 \
  --stock-ubo target/cef-ubo-helper/x86_64-pc-windows-gnullvm/release/mellowcef.dll "$UBO_ZIP"
```

The first command builds the extension helper DLL in its own directory. The second runs it with the stock CEF runtime in a temporary Wine prefix. A new tab and a comparison must both refuse to open before either contacts the test page. The helper must also reject a changed extension file and a comparison that requests a saved profile. The [Windows packager](../scripts/windows-zip.py) rejects this DLL next to stock CEF.

## Build the Mac package

Nobody has compiled this runtime on a Mac yet. The scripts, the helper and the packager are ready, and GitHub’s Mac runner [checks the helper with stock CEF](#test-the-mac-helper-with-stock-cef). Treat the first build as a test. Until it passes, the Mac app in the other guides runs stock CEF with the built-in blocker.

You need the following.

- A Mac with macOS 14 or newer. Xcode 26.6 or 27 has the SDKs that Chromium 158 is tested with. An Xcode with the macOS 15 SDK or newer can start the build, with a warning if the SDK is older than 26.5.
- The Metal toolchain, a separate download since Xcode 26, and CMake, Ninja, Rustup and Python 3.11 or newer. The commands below use Homebrew. The last one should print Python 3.11 or newer.
- 60 GB of free disk space for a first build and 20 GB to resume one. The downloads are about 5 GB.
- Time. On a 16-core Linux desktop, the Linux runtime takes a little over two hours of full load. The Mac build graph has about a third fewer steps. Expect 3 to 8 hours, and longer on a Mac with 8 cores or less. This is an estimate, not a measurement.

```sh
sudo xcode-select --switch /Applications/Xcode.app
sudo xcodebuild -license accept
xcodebuild -downloadComponent MetalToolchain
brew install cmake ninja python
python3 --version
```

Run everything from the repository root. The path of the work directory can’t contain spaces. Keep the Mac plugged in with the lid open. The script keeps it awake.

```sh
python3 helpers/cef/experimental/macos.py --prepare-only
python3 helpers/cef/experimental/macos.py
export MELLOW_MACOS_UBO_WORK="$PWD/target/cef-ubo"
scripts/desktop-lab.sh helpers/cef/experimental/check-macos.sh
scripts/desktop-lab.sh scripts/macos-app.sh
python3 scripts/check-macos.py "/path/to/Mellow Next.app"
```

1. The first command checks Xcode, the disk and every download, applies the patches and generates the build graph. Most setup problems show up here, before the long compile.
2. The second compiles the framework. Repeat it after an interruption and it continues where it stopped. Lower `--jobs` if the Mac runs out of memory. To keep the build elsewhere, pass the same `--work` directory to both commands and to `MELLOW_MACOS_UBO_WORK`.
3. With `MELLOW_MACOS_UBO_WORK` set, [check-macos.sh](../helpers/cef/experimental/check-macos.sh) runs the helper’s own tests. Then it opens local pages in temporary profiles. It ends the extension’s process to see that its tabs stop, moves a profile from stock Chromium to this runtime and goes through the dashboard, logger and element picker. Set `MELLOW_GECKO` to the absolute path of Mellow’s Gecko helper to add the Gecko comparisons.
4. The [app builder](../scripts/macos-app.sh) prints the path of **Mellow Next.app**. Add `MELLOW_WITH_GECKO=1` in front for Gecko. Use the printed path in the last command, which [checks the finished app](APPLE.md#run-the-mac-checks).

`macos.py` builds for Apple Silicon unless you add `--arch x64`. On an Intel Mac, add it to both `macos.py` commands. Apple Silicon can build the Intel framework too, but the rest of an Intel app needs an Intel Mac. To reuse a local copy of the extension, set `MELLOW_UBO_EXTENSION` to the path of the original Chromium ZIP.

The [macOS patch](../helpers/cef/experimental/macos.patch) changes where Chromium accepts the extension. Apple’s `codesign` treats every file next to an executable as code, so the extension is in the `Contents/Resources/mellow-ublock` folder of the nested Chromium app. The [packager](../scripts/macos-cef.py) signs the libraries, framework, helper apps and Chromium app in that order. It refuses an app if the desktop, helper, framework and extension don’t all belong to the same Chromium runtime. The release tools check this again.

The first time the new app opens a saved Chromium profile, macOS can ask for access to **Chromium Safe Storage** in your login keychain. That entry protects the cookies. An app with a local ad hoc signature counts as a different app after every rebuild. Choose **Always Allow** to keep the sign-ins.

### If a step fails

| Message or symptom | Likely cause |
|---|---|
| A message about Xcode, the SDK, Metal or disk space, right after the command starts | The message says what to install. Nothing has been changed yet. |
| `Unexpected SHA-256` or a failed download | The connection stopped or a proxy changed the file. Repeat the command. It keeps the finished downloads. |
| `git apply` stops | The source differs from the pinned version. Delete `target/cef-ubo/src` and repeat the command. If it happens again, one of the patches needs work. |
| `gn` stops, or reports an argument that has no effect | A build setting in `macos.py` doesn’t fit the Mac. Linux generated this graph with stand-ins for Apple’s SDK, so a Mac can still turn up a missing file. |
| An error in a header under `MacOSX.sdk` | This Xcode is too old or too new for Chromium 158. Use Xcode 26.6 or 27. |
| `Killed: 9`, or the Mac becomes unusable | Not enough memory. Repeat the command with a lower `--jobs`. |
| `Missing export cef_mellow_…` | The framework was linked without the Mellow patch. Delete `target/cef-ubo/src` and build again. |
| `The Mac app mixes parts of stock Chromium…` | `MELLOW_MACOS_UBO_WORK` wasn’t set for both the checks and the app, or an old file stayed behind. Repeat `scripts/desktop-lab.sh scripts/macos-app.sh` with the variable set. |
| `codesign` rejects a nested app or the extension folder | A file is in the wrong place in the bundle, or changed after signing. The path in the message is the one to look at. |
| `uBlock Origin didn’t pass the startup check` in every test | The test page got no answer from uBlock Origin in 15 seconds. Either the extension didn’t load from its new folder or the helper couldn’t watch its background process. The test output has the helper’s own error. |
| Only `blocker_process::every_tab_stops` fails | uBlock Origin works, but the helper doesn’t notice when its process ends. Don’t use this build for browsing. |

## Test the Mac helper with stock CEF

This check needs no Chromium build. It runs in the **macos** job of [Check Mellow](../.github/workflows/checks.yml).

```sh
MELLOW_MACOS_UBO_FIXTURE=1 scripts/desktop-lab.sh helpers/cef/experimental/check-macos.sh
```

The helper for uBlock Origin is paired with stock CEF, which lacks the Mellow patch. A new tab and a comparison must both refuse to open before either contacts the test page. The helper must also reject a changed extension file and a comparison that requests a saved profile.

## Remaining checks

Repeat the [extension upgrade](UPDATES.md#check-both-engine-upgrades) and reload tests on each new platform. Recheck the [source pins](../helpers/cef/experimental/sources.json), extension privileges, renderer sandbox and first-load behavior after every engine update. The macOS runtime hasn’t been built or tested on a Mac. Use test accounts only.
