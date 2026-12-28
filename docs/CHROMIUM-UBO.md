# Full uBlock Origin on Chromium

**28 December 2026 · Linux x64 source experiment**

A small Chromium patch let Mellow Next run the [official uBlock Origin 1.78.2 Chromium package](https://github.com/gorhill/uBlock/releases/tag/1.78.2) in the same off-screen panes used by the desktop app. The stock Chromium helper still uses the built-in blocker. The [stock CEF check](BUILD.md#check-full-ublock-origin-on-chromium) rejected the extension.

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

Across 48 fresh launches, split evenly between temporary and saved profiles, the first site request arrived 2.38–3.16 seconds after starting the helper. All 48 pages passed all three checks. Three processes ran at a time on one Linux host. The extra startup cost and the work of maintaining a Chromium patch are the main reasons this remains opt-in.

## Reproduce the experiment

Use the [Linux desktop dependencies](BUILD.md#desktop), Python 3.11 or newer, Git, GNU tar, patch, Ninja, jq and bubblewrap. Use an unprivileged account with user namespaces enabled. Allow ample disk space for both source and object files. The Chromium source archive alone is over 4 GB. Run from the repository root.

```sh
cargo build --locked --release -p mellow-desktop -p mellow-lab -p mellow-relay
scripts/desktop-lab.sh true
python3 helpers/cef/experimental/build.py --jobs 12
python3 helpers/cef/experimental/bundle.py
helpers/cef/experimental/check.sh
```

Reduce `--jobs` if memory is tight. Add `--prepare-only` to stop after preparing the source and checking the build graph. Repeat the build command to resume an interrupted compile. For a different work directory, pass the same `--work` path to both Python scripts. The [staging script](../helpers/cef/experimental/bundle.py) accepts `--archive` for a local copy of the official ZIP and `--destination` for a new bundle directory. It verifies the ZIP before extracting it. If you change the destination, set `MELLOW_CEF_UBO` to the absolute path of the new helper before running the checks.

The [13 offline tests](../crates/host/tests/web/chromium_ubo.rs) cover the first page, site exceptions, the popup, logger, dashboard, element picker, a saved picker rule and a modified extension. They also check that linked input starts in a fresh profile and rejects settings for an existing profile, inspector or probe.

For three more checks, set `MELLOW_GECKO` to the absolute path of Mellow’s Gecko helper before running `check.sh`. Chromium and Gecko replay the same actions and pause on a mismatch. Each engine also applies a [dynamic rule](https://github.com/gorhill/uBlock/wiki/Dashboard:-My-rules). The test enables advanced mode in the dashboard and commits a block on one site. A second site can still load the script. The rule survives a restart and has no effect in a separate profile.

To try the shield in the sidebar, run a separate demo with synthetic data.

```sh
export MELLOW_CEF_UBO="$PWD/target/cef-ubo/bundle/mellowcef"
scripts/desktop-lab.sh target/release/mellow-lab demo 2
unset MELLOW_CEF_UBO
```

Only Chromium tabs in ordinary Spaces use this helper. Those Spaces share site data for this helper, separate from stock Chromium and Gecko. Isolated Spaces (with or without a password) and Preview stay on the standard helpers. Keep the bundle path stable because Chromium derives the unpacked extension ID from it. Close the demo before changing builds.

## Remaining checks

Test extension restarts during a page load and rehearse a signed update on each platform. Recheck the [source pins](../helpers/cef/experimental/sources.json), extension privileges, renderer sandbox and first-load behavior after every engine update. We have no Windows or macOS build of this patch yet. Use test accounts only.
