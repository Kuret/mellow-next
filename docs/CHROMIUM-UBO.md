# Full uBlock Origin on Chromium

Mellow Next runs the [official uBlock Origin 1.78.2 Chromium package](https://github.com/gorhill/uBlock/releases/tag/1.78.2) with a [patched Chromium runtime](../helpers/cef/experimental/ublock-origin.patch). Standard Chromium uses the built-in blocker.

## Windows x64

In a personal build that includes `cef-ubo`, open a page, press **Ctrl+E**, and choose **Chromium + uBO**. Choose the shield to open uBlock Origin or its logger. You can compare this engine with standard Chromium on the same page. Each has its own sign-ins, site data and filter settings. A [linked comparison](BROWSER.md#compare-with-linked-input) uses the same profile as your other **Chromium + uBO** tabs in that Space, including its sign-ins and filter settings.

To build the package on x64 Linux, follow the [Windows build instructions](BUILD.md#windows-and-macos). You also need Git, patch, GNU tar, Ninja, ripgrep, LLVM tools, Python 3.11 or newer and room for the Chromium sources and object files. Run as an unprivileged user. The [toolchain script](../helpers/cef/experimental/windows_toolchain.py) uses [xwin](https://github.com/Jake-Shadle/xwin) for Microsoft’s Windows SDK and C++ libraries. Review the license before accepting it. For an unattended build, add `--accept-license` only if you agree.

```sh
python3 helpers/cef/experimental/windows.py --jobs 8
MELLOW_WINDOWS_UBO_WORK="$PWD/target/cef-ubo" scripts/windows-cross.sh
python3 scripts/windows-smoke.py target/dist/Mellow-Next-Windows.zip --x11 --ubo
python3 scripts/windows-ui.py target/dist/Mellow-Next-Windows.zip --ubo
```

Add `--prepare-only` to the first command to check the toolchain and build graph. Repeat the command without that flag to start or resume the build. To reuse a local extension archive, set `MELLOW_UBO_EXTENSION` to the path of the original Chromium ZIP. The [packager](../scripts/windows-ubo.py) checks the patched library, helper and extension. Keep `cef` and `cef-ubo` together in the extracted ZIP.

The [host tests](../crates/host/tests/web/chromium_ubo.rs) exercise the packaged Windows helper under Wine. The window check switches engines, opens the logger and switches back to the original profile. Both use local test pages.

## Try the Linux package

When the extracted folder includes `cef-ubo`, follow the [launcher instructions](BROWSER.md#try-full-ublock-origin-in-chromium-on-linux). Use a test profile. The helper needs a [Linux pidfd](https://man7.org/linux/man-pages/man2/pidfd_open.2.html) to monitor uBlock Origin’s background renderer. If the operating system denies pidfd access, the startup check fails.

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
2. At launch the helper [checks the installed files](../helpers/cef/src/ubo/package.rs) against a pinned digest. It refuses to open pages with a damaged extension or an incompatible CEF library. The extension runs without component privileges. The built-in Chromium blocker stays off for these tabs.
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

The [18 offline tests](../crates/host/tests/web/chromium_ubo.rs) cover the first page, site exceptions, the popup, logger, dashboard, element picker, a saved picker rule and rejection of a modified extension. The [editor test](../crates/host/tests/web/partitions.rs) types a cosmetic rule in **My filters** and applies it. After restarting, the element stays hidden in that profile and visible in a fresh one. The tests also check that linked input shares the extension profile of its Space. A dedicated helper for one page still rejects an existing profile, inspector or probe.

The [filter list test](../crates/host/tests/web/filter_list.rs) imports a list in the dashboard and refreshes it through a redirect to a second local server. The first run exposed a bug. With the dashboard open, [CEF’s request context](https://github.com/chromiumembedded/cef/blob/89004482e7003e635a6178275ac8c294c1512103/libcef/browser/net_service/resource_request_handler_wrapper.cc#L1233-L1256) sent uBlock Origin’s background downloads through the dashboard’s resource checks. Mellow rejected even the extension’s own list updates. The helper now accepts [background requests](../helpers/cef/src/worker.rs) from the verified extension for HTTP or HTTPS lists. The request must be a GET with no body, no attached CEF browser or frame and no credentials in the address. The same check applies after redirection. The dashboard itself still loads only bundled content and local images.

For four more checks, set `MELLOW_GECKO` to the absolute path of Mellow’s Gecko helper before running `check.sh`. The same list update runs in Gecko. Chromium and Gecko replay the same actions and pause on a mismatch. Each engine also applies a [dynamic rule](https://github.com/gorhill/uBlock/wiki/Dashboard:-My-rules). The test enables advanced mode in the dashboard and commits a block on one site. A second site can still load the script. The rule survives a restart and has no effect in a separate profile.

Four [failure tests](../crates/host/tests/web/blocker_exit.rs) cover a renderer crash and a reload from the extension dashboard. Each runs in a temporary profile and a saved profile, with two pages open. Both pages must stop, no further script request may reach the server and a retry must pass the startup check. The tests use private PID and network namespaces. The archive excludes the test helper.

An interrupted reload can leave a saved profile waiting for Chromium to finish reloading the extension. At the next launch, Mellow asks Chromium to finish the reload only if `DISABLE_RELOAD` is the verified package’s only disable reason. Chromium still decides whether to enable it.

To include the optional helper in the Linux desktop archive, run the following after building CEF. The package includes the standard helper too.

```sh
MELLOW_CHROMIUM_UBO_WORK="$PWD/target/cef-ubo" scripts/linux-package.sh
```

Set `MELLOW_CHROMIUM_UBO_ARCHIVE` to the absolute path of a local copy of the upstream ZIP to reuse it. Test the extracted archive with `MELLOW_BIN` set to its `Mellow-Next` directory and `python3 scripts/browser-smoke.py --mixed --packaged-ubo` on a [private display](BUILD.md#reproduce-the-checks). See the [signed update rehearsal](UPDATES.md#check-both-engine-upgrades) for the download test.

For a separate demo from the source build, run these commands.

```sh
export MELLOW_CEF_UBO="$PWD/target/cef-ubo/bundle/mellowcef"
scripts/desktop-lab.sh target/release/mellow-lab demo 2
unset MELLOW_CEF_UBO
```

With the optional helper, ordinary Spaces share one Chromium profile. Each passwordless isolated Space has its own profile and uBlock Origin settings. These profiles are separate from stock Chromium and Gecko. Protected Spaces and Preview use the standard helpers. This build gives its copy of uBlock Origin a stable ID, so a saved rule follows the profile when you move the app. Older source builds used a path-based ID. Export any rules from those builds before upgrading.

For a saved profile test, set `MELLOW_CEF_UBO` to `$MELLOW_BIN/cef-ubo/mellowcef` and run `python3 scripts/browser-smoke.py --device-sites`. The test opens the uBlock Origin logger in a passwordless isolated Space. It checks which profile each Space used, restarts the browser and verifies that clearing the isolated profile leaves the ordinary sign-in intact.

## Test the Windows helper with stock CEF

This check verifies that a helper for full uBlock Origin refuses to load a page with the standard runtime.

On Linux, use the [Windows build tools](BUILD.md#windows-and-macos), Wine and Xvfb. Start with a Windows ZIP built from this checkout and the official [uBlock Origin 1.78.2 Chromium ZIP](https://github.com/gorhill/uBlock/releases/tag/1.78.2). Set `UBO_ZIP` to the path of that extension ZIP.

```sh
scripts/windows-cross.sh --ubo-fixture
python3 -B scripts/windows-smoke.py target/dist/Mellow-Next-Windows.zip --x11 \
  --stock-ubo target/cef-ubo-helper/x86_64-pc-windows-gnullvm/release/mellowcef.dll "$UBO_ZIP"
```

The first command builds the extension helper DLL in its own directory. The second runs it with the stock CEF runtime in a temporary Wine prefix. A new tab and a comparison must both fail before they contact the test page. The helper must also reject a changed extension file and a request to open a saved profile from a dedicated helper. The [Windows packager](../scripts/windows-zip.py) rejects this DLL in the standard `cef` folder.

## Remaining checks

Repeat the [extension upgrade](UPDATES.md#check-both-engine-upgrades) and reload tests on each new platform. Recheck the [source pins](../helpers/cef/experimental/sources.json), extension privileges, renderer sandbox and first-load behavior after every engine update. The macOS build still needs a patched CEF runtime. Use test accounts only.
