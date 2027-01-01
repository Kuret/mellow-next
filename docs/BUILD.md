# Build Mellow Next

Run commands from the repository root. Rustup reads the toolchain pin. Keep Cargo’s default `target` directory. The scripts use it for generated bindings, native libraries and downloaded browser components. The main workspace, CEF helper and WebKitGTK helper each have their own lockfile.

## Choose the checks to run

Run focused tests during development. Use Linux for the [Android builds](#mobile), [Windows cross-build](#windows-and-macos), local browser tests and the Rust libraries in the [Apple kits](#apple-builds). Use a Mac for the final Apple apps. Keep device profiles, relay setup files, signing keys and private downloads off the runners.

On a public repository, [Check Mellow](../.github/workflows/checks.yml) compares the whole push to `master` and runs the checks selected by [the changed paths](../scripts/release_suites.json). Shared session code runs on Linux, Windows, macOS and the iPhone Simulator. App-only Swift changes run the iOS Simulator checks. Most documentation changes skip the platform jobs. The Linux lab embeds `docs/APPLE.md`, `docs/BROWSER.md` and `docs/PERSONAL-SYNC.md`, so editing any of them runs the core checks. Unknown paths run every check.

Before a release, open **Actions → Check Mellow → Run workflow**, select `master`, set **Run all checks or select a platform** to **all** and start the run. To repeat one check, set that field to **core**, **macos**, **ios**, **android** or **ladybird**. Choose **windows** to run both the Windows desktop and Ladybird jobs.

The desktop jobs run Rust tests on Windows x64 and an Intel Mac. The Mac job also builds and signs the Chromium helper. The Ladybird job tests the stock Ladybird Windows alpha. The [iOS Simulator checks](../.github/workflows/ios-simulator.yml) run the iPhone UI tests on Apple Silicon. To repeat them on an Intel Mac, open **Actions → iOS Simulator checks → Run workflow**, set **Mac processor** to **Intel** and start the run. These jobs use standard GitHub-hosted runners and publish no packages. Still test the packaged apps and the [five-device handoff](HARDWARE.md#run-the-handoff) before release.

### Verify a release on Linux

Use Python 3.12 or later, the Linux build tools, Sway, grim and wtype. Run from a checkout that matches the packages. The runner builds test binaries but leaves the packages alone.

```sh
python3 -B scripts/release_check.py --since master
python3 -B scripts/release_check.py --tier candidate --since master --list
python3 -B scripts/release_check.py --tier candidate --artifact tar=/path/to/Mellow-Next-Linux-x64.tar.gz
python3 -B scripts/release_check.py --suite windows-general --artifact win=/path/to/Mellow-Next-Windows.zip
python3 -B scripts/release_check.py --tier nightly
python3 -B scripts/release_check.py --final
```

| When | Checks |
|---|---|
| Every change | Python, Node, Rust unit tests, `mellow-compare` and the Gecko ordering test. Changes to `mellow-compare` also run the comparison, consent and linked-safety engine tests. |
| Candidate | Add the affected package, window and Android checks. Omit `--since` to consider every candidate suite. |
| Final | Freeze the packages. Run all change, matcher, candidate and release checks once, including Windows host tests, upgrades from the published apps, sign-ins, launches and the publish dry run. Verify the device reports and the full hosted run. Record SHA-256 sums. |
| Nightly | Repeat the sensitive tests, measure scrolling, stress cold starts and check stock Chromium and headless Gecko separately. |

[The suite file](../scripts/release_suites.json) gives the default package paths. Override each with `--artifact NAME=PATH`. Supply the published ZIP and tarball as `previous_win` and `previous_tar`. The dry run stages all seven downloads in a disposable directory. Put `apksigner` and `aapt2` on `PATH`.

Each entry in `paths` lists path prefixes, hosted jobs and local suite groups. The first matching prefix wins for each file. An unknown path selects every regular check and disables reuse. When adding a suite, declare its command, inputs, package members, minimum test count and memory in GiB. Keep an engine’s shared settings in `profiles`. The blocker entries under `planned` describe future tests. Move them to `suites` when their commands exist.

The runner reuses a pass only when its log remains and the command, scripts, fixtures, test binary and selected package contents match. A missing input or unclassified package file forces a run. Use `--rerun` for fresh results. Nightly and final runs always start fresh. Missing output, short counts and flaky results fail the run.

Logs, timings, `summary.json` and `summary.md` go under `~/.local/state/mellow/checks`. Use `--results` to choose another directory outside the checkout. Use disk storage for results and temporary files. Keep `MELLOW_CHECK_TMP` short, preferably `/var/tmp` (the default), so Chromium’s socket path fits.

Independent window checks use two jobs by default. Set `--jobs 1` for a serial run. The runner reserves 12 GiB, shares `/var/tmp/mellow-heavy.lock` with other builds and limits each job in a systemd user scope where available. Without scopes it checks available memory before each job.

The Windows host suite uses two lanes by default, each with a private display and Wine prefix. A new ZIP or Wine version rebuilds the template. Before the runner copies the template, it starts Gecko there twice, because the first start in a new prefix can crash in Wine. The second start must succeed. `warm-1.log` and `warm-2.log` include Wine’s errors. `lanes.json` lists both starts under `warm`. The runner balances lanes by previous test times and runs focus and timing checks alone. Use `--lanes 1` to run serially. `--lanes 3` requires measured peaks from two lanes and 20% headroom above the projected peak. A parallel failure gets one retry alone. Both attempts stay in the logs.

### Collect release evidence

Run **Check Mellow** with **all** once on the release commit. This skips the Cargo cache on every job and repeats only the WebKit test on iOS. The runner reads the result with `gh`. It never starts a hosted run.

After the [device checks](HARDWARE.md#run-the-handoff), save `evidence/android-device.json` and `evidence/apple-launch.json` directly under `--results`. Each report needs the full Git SHA in `commit`, a `sha256` object keyed by package filename and a `passed` object mapping each check to its log path or URL. Run `python3 -B scripts/release_check.py --final --list` and use the names after `--tests` in the two device commands. The runner checks the commit, package hashes and presence of those references. Review the referenced logs yourself.

### Investigate a rare startup failure

Force the suspected ordering in a regression test first. See `gecko_waits_for_the_empty_document_before_loading_the_pane` in [the host tests](../crates/host/src/pipe/profile.rs). Set `MELLOW_CEF_OSR` and `MELLOW_GECKO` to the packaged helpers, then sample fresh processes.

```sh
python3 -B scripts/cold_starts.py pair 130 --rate 3/130
```

Choose `chromium`, `gecko` or `pair`. The first failure stops the run and keeps the logs. At three failures per 130 independent starts, 130 attempts have a 95.2% chance of exposing at least one failure. A clean run cannot rule out a rarer race. The nightly Linux check samples 200 headless pairs.

## Core and relay

Use a C/C++ toolchain, CMake and Rustup. Only the desktop and engine tests need a display stack.

Run `mellow-relay --version`, `mellow-lab --version` or `mellow-desktop --version` to print the version without opening a profile or starting a service. Builds from a checkout or Git archive include the first 12 characters of the source commit. If the revision is unavailable, the source label reads `local`. The label identifies the base commit and omits uncommitted changes. Use [release signatures](UPDATES.md) to verify a download.

```sh
cargo test --locked -p mellow-address -p mellow-blocking -p mellow-model -p mellow-relay -p mellow-sync -p mellow-lab -p mellow-session -p mellow-zen
cargo build --locked --release -p mellow-lab -p mellow-relay
```

The model owns stable IDs, command ordering rules, folder recovery and split trees. The relay orders encrypted envelopes per stream and commits them to SQLite before publishing. The sync client applies edits in sequence, replays its durable local queue and keeps receipt and application positions separate while locked. The session crate exposes that same state to GPUI and to the generated Kotlin and Swift bindings.

On each connection, the sync client offers [compact sync messages](../crates/wire/src/compact.rs) in the JSON handshake. The relay can then send compact edits and receipts during replay and live delivery. The client waits for the relay to confirm support before uploading compact edits. Earlier builds keep using JSON in both directions. The encrypted content, operation ID and saved log stay the same.

The relay upgrades databases from schema versions 1 through 8 to version 9 when it opens them. It can verify and restore backups from versions 6 through 9. Stop older writers and back up the database with the existing relay binary before upgrading. Existing test streams keep their original access rules. Only a fresh personal relay accepts device linking from the browser. Use matching clients. A protected Space has its own stream, sequence, ciphertext journal and replay cursor. The relay checks membership against the parent at its current epoch. Ordinary records contain the opaque reference, salt and wrapped key. The Space name and tabs stay in the child stream. Creating or unlocking a Space uses the second [Argon2id profile in RFC 9106](https://www.rfc-editor.org/rfc/rfc9106.html#section-4) through [RustCrypto](https://docs.rs/argon2/latest/argon2/). Each attempt needs 64 MiB of working memory. Each protected Space still requires its own password.

The [profile store](../crates/session/src/storage.rs) seals ordinary credentials under a separate random key for each profile. The platform protects that key with [DPAPI](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata), [Android Keystore](https://developer.android.com/privacy-and-security/keystore), [Apple Keychain](https://support.apple.com/guide/security/keychain-data-protection-secb0694df1a/web) or [Secret Service](https://specifications.freedesktop.org/secret-service/latest/). iOS uses device-only access while unlocked. The ad hoc macOS app uses the login keychain. If the key is missing, the browser leaves the unreadable file in place. The standalone lab and explicit profile files stay in plain text.

The [Zen reader](../crates/zen/src/lib.rs) accepts up to 32 MiB of input and 64 MiB after decompression. It maps IDs to the destination stream. The [session review](../crates/session/src/import.rs) binds a one-use ticket to the reviewed model. When the destination is an isolated Space, selecting a container replaces the chooser ticket with a new ticket for that source alone. A locked Zen Space appears only after the user unlocks or creates a protected Space. On confirmation, the recovery copy, local commands and outbox commit together. Never test this with an existing user profile.

### Check first sync

Run both [direct TLS tests](../crates/sync/tests/devices/join.rs) on a single Linux host with fresh test data. Each test removes a device, commits 10,000 mixed edits, waits for an encrypted checkpoint and adds another 37 tabs. One test links two new devices. In the other, two returning devices have each made a confirmed edit before going offline. In each test, one client uses the checkpoint. The test then clears only the checkpoint cache. The other client must reach the same state by replaying the log.

```sh
cargo test --locked --release -p mellow-sync --test devices join::direct_tls -- --ignored --test-threads=1 --nocapture
```

Personal clients advertise checkpoint support on the live socket. The [relay](../crates/relay/src/log/checkpoint.rs) keeps one encrypted copy per stream, up to 8 MiB per stream and 32 MiB in total. The [client](../crates/sync/src/replica/exchange.rs) checks the stream, keys, sequence and anchor edit, then saves the verified state and cursor in one transaction. A new device with any pending edits reads the full log. Locked devices receive only encrypted entries.

A [returning device](../crates/sync/src/replica/exchange/resume.rs) checks the last entry it saved against the original in the log. It can skip at least 512 edits by other devices when the checkpoint is smaller and accounts for every author. The device saves both ends of the interval, proof of the gap, the new state, undo records and the cursor in one transaction. It keeps all local counters and pending edits. On restart it checks every gap before using the saved state. [Socket tests](../crates/sync/tests/devices/resume.rs) cover two successive gaps, a pending conflict, a key change and a close after the checkpoint.

The client replays the missing edits if a transfer fails, a receipt is unresolved, more than 512 local edits are pending or it cannot reconstruct the order of remote closes. An inconsistent log pauses sync. Older relays can still replay the log. After a successful checkpoint transfer, keep the updated client on that device. Earlier builds cannot open a local journal with gaps between entries.

### Package the personal relay

On x64 Linux, run `scripts/relay-package.sh`. The archive includes the relay, the `mellow-sync` launcher, the `mellow-rescue` offline client, [`mellow-relay-update`](UPDATES.md#on-a-linux-relay-host) and the [setup guide](PERSONAL-SYNC.md). The regular Linux browser archive includes the relay, launcher and rescue tool. You can also use `scripts/mellow-sync` from the repository after building the release relay.

For the static releases, install the two Rust musl targets, Zig, `llvm-ar`, `readelf` and Python 3.11+. Building a container image also needs a running Docker engine with Buildx. The [image](../crates/relay/Dockerfile) uses a `scratch` base. Only the static relay executable and a private empty directory go into the image. Keep the rescue tool on a trusted Linux computer.

```sh
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
export MELLOW_DIST="$PWD/target/dist/relay"
for cpu in x86_64 aarch64
do
    scripts/relay-package.sh --static "$cpu"
    scripts/relay-image.sh "$cpu"
done
```

To build the one-line installer, substitute the HTTPS URL of the directory that will serve both Linux archives. The [builder](../scripts/relay-installer.py) embeds the two SHA-256 digests and the download URL. Run it again for every release.

```sh
scripts/relay-installer.py --command "$MELLOW_DIST" https://downloads.example.org/relay
```

Publish `install.sh` beside the two archives. Give users the printed command through a channel they trust. The command downloads the installer with `curl` or `wget`, then checks its SHA-256 checksum with `sha256sum` or OpenSSL before running it. A saved command fails if the installer changes. Get a fresh command from the same trusted channel. Anyone who can replace the command can also change the checksum.

To add the two archives, two images, installer and checksums to a [private preview](TWO-DEVICE.md), run `scripts/prepare-server.py TRIAL_ROOT "$MELLOW_DIST"` after `scripts/prepare-personal.sh`. It checks each release against the local binaries and creates the installer with the host’s configured HTTPS address. Restart the preview once to enable the new routes. Later updates replace the files together. Nothing is uploaded to a public host.

Use `scripts/test-personal-sync.sh 19455` for a disposable integration test. It starts a temporary private Tailscale Serve mapping on the requested port, links five Rust clients, measures 101 edits, removes a device, redeems a recovery code and verifies a backup of the running relay. The test removes its private directory and mapping on exit. All clients run on the same host. The timings end when the models agree.

To test a [restore](PERSONAL-SYNC.md#restore-to-a-new-relay), install Python’s `pexpect` module and run the following commands. The last one tests both hidden prompts with disposable data. It verifies a manual backup, restarts the relay with [daily backups](PERSONAL-SYNC.md#keep-daily-backups) enabled and restores the automatic copy to a new relay. A second client then links over HTTPS. The test removes the temporary files and Serve mapping on exit.

```sh
cargo test --locked -p mellow-sync -p mellow-relay --features restore
cargo build --locked --release -p mellow-sync --features restore --bin mellow-rescue
MELLOW_DRILL_RESCUE="$PWD/target/release/mellow-rescue" scripts/test-personal-sync.sh 19455
```

To run the same drill over direct TLS on loopback, use `scripts/test-personal-sync.sh --direct 19456`. The drill changes the server key on the running relay before taking a backup. Set `MELLOW_DRILL_RESCUE` as above to restore the backup with the original recovery code. Set `MELLOW_DRILL_PREVIOUS` to the path of an earlier `mellow-sync` launcher to test an upgrade after the devices have linked. Use `scripts/browser-smoke.py --change-server` for the two-window approval and recovery test on Linux. The [direct listener](../crates/relay/src/direct.rs) limits pending handshakes, connection attempts per source and total connections. [Both sides](../crates/wire/src/direct.rs) use [rustls](https://docs.rs/rustls/latest/rustls/crypto/aws_lc_rs/index.html) with the AWS-LC provider. They require TLS 1.3, X25519MLKEM768, ML-DSA-65 and either AES-256-GCM or ChaCha20-Poly1305. The client verifies the full server key fingerprint from the setup code. The relay checks the device key against its roster. A direct relay rejects ordinary bearer credentials. The [setup guide](PERSONAL-SYNC.md#direct-tls) describes the experimental protocol and how to bind it to a private interface.

For the private proxy transport, the relay also accepts `mellow-relay serve DB 127.0.0.1:9127` or, on Unix, `mellow-relay serve DB unix:/absolute/private/path.sock`. A private HTTPS proxy must support WebSocket upgrades and forward authorization headers at `/v1/live`, `/v1/link`, `/v1/devices`, `/v1/recovery` and `/v1/checkpoint`. Do not log bearer credentials. Public hosting has not been tested.

## Desktop

**Linux x64** · Install a C/C++ compiler, Clang, CMake, pkg-config, GLib, fontconfig, FreeType, X11/XCB, Wayland, libxkbcommon, GBM and Pixman development files. The app needs fonts and a Vulkan or EGL driver. On Mesa 22.3, software Vulkan can leave the window blank. Install Mesa’s OpenGL and EGL drivers. To save a browser profile, unlock the Secret Service keyring first. With D-Bus, `busctl` and GNOME Keyring installed, run `scripts/test-keyring.sh`. It checks a new keyring, a restart and a missing key in an isolated session. For real engines, install GTK 3, NSS, the usual Firefox and Chromium runtime libraries, Python 3, curl, binutils, tar, gzip, xz and bzip2. Use a regular user with working browser sandboxes. Keep the engine archive in a writable location that supports hard links.

```sh
cargo build --locked --release -p mellow-desktop -p mellow-lab -p mellow-relay
python3 helpers/gecko/build.py linux
scripts/desktop-lab.sh target/release/mellow-lab demo 2
scripts/linux-package.sh
```

The [desktop launcher](../scripts/desktop-lab.sh) builds the stock CEF helper and picks up a staged Linux Gecko build. The launcher also makes the [older controlled engine tests](../scripts/linux-engines.sh) available. Close the demo before packaging. The archive goes to `target/dist`. Extract it into a fresh directory. Set `MELLOW_WITH_GECKO=0` for a CEF-only browser package. The separate Firefox probe still ships for the lab.

### Build for Debian 12

The private Linux archive targets glibc 2.36 on x86-64. A build on a newer host can make even the first window require newer libraries. To match that glibc target, install bubblewrap and binutils on the build host. Prepare an unpacked Debian 12 amd64 root with the following packages and their dependencies. The root needs a standard `/usr` layout and an empty `/mnt`.

```sh
apt-get install --no-install-recommends \
    build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev \
    libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
    libgbm-dev libglib2.0-dev libwayland-dev libfontconfig1-dev libfreetype-dev libpixman-1-dev \
    libvulkan-dev libssl-dev libzstd-dev libclang-dev clang lld cmake ninja-build \
    perl nasm ca-certificates git python3
```

Run the following on the build host after installing the [Gecko prerequisites](#test-webrender-output-from-source). Replace the path with the unpacked root.

```sh
cargo fetch --locked --target x86_64-unknown-linux-gnu
MELLOW_LINUX_COMPAT_ROOT=/path/to/debian-12 MELLOW_GECKO_AUDIO=1 scripts/linux-package.sh
```

The [offline build](../scripts/linux-baseline.sh) mounts the Debian root, Rust toolchain, sources and crate archives read-only. It writes the desktop, lab, relay and rescue tools under `target/linux-compat/bin/release`. Gecko uses [Mozilla’s pinned sysroot](https://firefox-ci-tc.services.mozilla.com/api/queue/v1/task/U73-EM1wRTObw63G24CSQA/artifacts/public/chain-of-trust.json) under `target/gecko-audio-compat`. To refresh only its JavaScript, run `python3 helpers/gecko/compositor.py linux --audio --linux-compat --refresh`.

The remaining engine helpers build on the host. Before packaging, the [runtime check](../scripts/linux-runtime.py) scans every ELF file for glibc, libstdc++, C++ ABI and GCC symbol versions beyond the Debian 12 limits. It cannot verify that a machine has the required shared libraries or graphics drivers. Run the [X11 checks](#run-on-x11) on the target distribution too. Optional WebKit still needs WebKitGTK 6.0 version 2.54.6 or later.

### Override the color scheme

To force light or dark pages instead of the operating system’s setting, set `MELLOW_COLOR_SCHEME` to `light` or `dark` before starting the desktop app. Mellow’s own windows do not change. Any other value has no effect. The app also passes the resolved scheme to each page helper in `MELLOW_COLOR_SCHEME`.

The [engine tests](../crates/host/tests/color_scheme.rs) start each engine in light and in dark, switch while pages are open and check the painted colors. Set the helper variables shown in the commands below. Leave `MELLOW_COLOR_SCHEME` unset. Ladybird needs `MELLOW_LADYBIRD_BROWSER` and `MELLOW_LADYBIRD_RUNTIME`.

```sh
scripts/desktop-lab.sh cargo test --locked -p mellow-host --test color_scheme -- --ignored chromium_pane chromium_tabs chromium_protected chromium_starts gecko_
MELLOW_GECKO_WAYLAND=0 scripts/desktop-lab.sh cargo test --locked -p mellow-host --test color_scheme -- --ignored gecko_
MELLOW_WEBKIT=/absolute/path/to/mellow-webkit cargo test --locked -p mellow-host --test color_scheme -- --ignored webkit_
cargo test --locked -p mellow-host --features windows-ladybird --test color_scheme -- --ignored ladybird_
python3 scripts/windows-smoke.py target/dist/Mellow-Next-Windows.zip --color-scheme --x11
```

Run `chromium_tools_keep_the_live_value` on a private Wayland display. It opens the developer tools.

The [window test](../scripts/color-scheme-smoke.py) starts the desktop app with a stand-in portal on a private session bus. It needs the [display tools](#reproduce-the-checks), GNOME Keyring and PyGObject. Use `--x11` for Xvfb.

```sh
scripts/desktop-lab.sh python3 scripts/color-scheme-smoke.py
scripts/desktop-lab.sh python3 scripts/color-scheme-smoke.py --x11
```

### Test the saved graphics setting

Use the [desktop setting](BROWSER.md#hardware-acceleration) in an ordinary Space. A launch override takes precedence over the saved setting. For a recovery launch, quit all windows and run the command for your system in the extracted folder.

```sh
# Linux
MELLOW_ACCELERATED=0 ./Mellow-Next
```

```powershell
# Windows personal build
$env:MELLOW_ACCELERATED = "0"
Start-Process .\mellow-desktop.exe
Remove-Item Env:MELLOW_ACCELERATED
```

In the two-device Windows package, use `Mellow-Next.exe`. To keep software rendering for the next launch, choose **Use software rendering** in Settings. Closing the window without changing Settings leaves the saved choice in place.

On Linux, use the [graphics test](#chromium-graphics-on-linux) with `--saved-setting --validate` and repeat with `--gecko`. The test changes the setting through Finder, restarts with a software override, then restarts without the override. It checks GPU imports, animated pixels and Finder at three scales. It also checks that choosing software rendering stops the imports on the next launch. Run the Gecko test on a system with exactly one accessible DRM render node. On a system with several GPUs, [choose a node explicitly](#gecko-graphics-on-linux) for a separate test.

For Windows, run the [window test](../scripts/windows-ui.py) with `--saved-setting` in system Wine. It checks the fallback to software rendering, a live draft and Preview. Run it again with `--graphics --proton "$PROTON_FILES"` on a GPU to check Direct3D imports, recovery after stopping the helper and switching between a still page and an animation. Each test uses a fresh profile. Test [text fields on native Windows](RESULTS.md#windows-graphics-on-linux) as well.

### Chromium graphics on Linux

On Wayland, Chromium uses a supported GPU for ordinary and passwordless isolated tabs and shares GPU buffers with the desktop window, unless you chose software rendering in Settings. If Mellow Next can’t open a DRM render node, pages use software rendering. Set `MELLOW_ACCELERATED=1` to let Chromium use the GPU and still send pixels to the desktop window. Set `MELLOW_ACCELERATED=shared` to share GPU buffers regardless of the saved setting. Set it to `0` to force software rendering. Preview and protected Spaces keep using software rendering. Quit all windows and unset the variable to use the saved setting.

The helper copies CEF’s borrowed image into a separate linear DMA-BUF while the paint callback is running. GPUI imports that copy as a Vulkan texture. If the window driver cannot import the buffer, the shell reads the same frame into memory. The [vendored GPUI renderer](../vendor/gpui_renderer_wgpu/Cargo.toml) comes from gpui_renderer_wgpu 0.3.0 at revision `531fd5d`. The local changes add external images, enable an optional Vulkan device extension and fix shader validation for SPIR-V 1.6.

To run the [graphics test](../scripts/graphics-smoke.py), use the display tools listed under [Reproduce the checks](#reproduce-the-checks) and a render node you can access. Replace the example node with yours. Install Vulkan validation layers for `--validate` and SPIRV-Tools for the shader test.

```sh
export MELLOW_TEST_RENDER_NODE=/dev/dri/renderD129
scripts/desktop-lab.sh python3 scripts/graphics-smoke.py --validate
scripts/desktop-lab.sh python3 scripts/graphics-smoke.py --timings
cargo test --locked -p mellow-desktop --test vulkan -- --include-ignored
unset MELLOW_TEST_RENDER_NODE
```

To exercise readback, add `--window-icd /path/to/lvp_icd.json --expect-readback` on a machine with Lavapipe. To log texture sizes and import intervals in a regular run, set `MELLOW_GRAPHICS_TRACE=1` with `MELLOW_ACCELERATED=shared`. The measurements cover all windows in that process.

### Desktop Gecko

Gecko’s blocker is compiled to WebAssembly. Run `rustup target add wasm32-unknown-unknown` first.

Run the [Gecko builder](../helpers/gecko/build.py) on Linux with Python 3.11+, Git, Node.js, make, GNU tar, curl and the [Mozilla build prerequisites](https://firefox-source-docs.mozilla.org/setup/linux_build.html). For Windows, install 7-Zip with `7z` on PATH. For a Mac target, install `7zz` or `7z` and `rsync`. The first run unpacks the source tree and runs Mozilla’s [artifact build](https://firefox-source-docs.mozilla.org/contributing/build/artifact_builds.html) with the matching native libraries. The build, caches and temporary source checkout stay under `target/gecko-build`. Use a filesystem with room for an expanded browser source tree.

```sh
python3 helpers/gecko/build.py linux windows macos
python3 helpers/gecko/build.py --refresh linux windows macos
```

Use the second command after JavaScript-only changes. See the [Gecko build notes](../helpers/gecko/NOTICE.txt) for exact sources and licensing. A private helper connects back once to the local shell. It follows the [site data setting](BROWSER.md#site-data-on-this-device) for that profile or isolated Space. A regular Firefox executable has no Mellow integration.

On Linux each Gecko profile connects to a private Wayland compositor. Each page uses shared memory by default. The compositor pairs each blank window with a view ID before the page loads. Set `MELLOW_GECKO_WAYLAND=0` to test the separate headless path. The Windows build uses that path and reads each frame back from Gecko’s own compositor, with Mozilla’s unmodified binaries and software rendering. If pages stay white or stop updating, set `MELLOW_GECKO_SNAPSHOT=1` to ask each page to paint itself again for every frame instead. That path is slower. The Mac build still uses it. Chromium supplies off-screen paint buffers through the CEF helper. Keep the staging directory and helper protocol in sync with the desktop binary.

### Linux page audio

The desktop app looks for the local socket at `$XDG_RUNTIME_DIR/pulse/native`. It accepts a [Unix socket](https://www.freedesktop.org/wiki/Software/PulseAudio/Documentation/User/ServerStrings/) owned by the current user in a private runtime directory. Both PulseAudio and [PipeWire’s PulseAudio service](https://docs.pipewire.org/page_module_protocol_pulse.html) can provide it. The app ignores `PULSE_SERVER` and other custom PulseAudio addresses. It keeps the renderer’s home and runtime directories separate.

For Gecko, use the [native build prerequisites](#test-webrender-output-from-source) for Linux. The [audio patch](../helpers/gecko/compositor/audio.patch) names new and renamed streams `Mellow Next audio`. The browser checks the installed library against its build stamp before connecting Gecko to the mixer. Artifact builds and the separate WebRender experiment stay silent. The audio build uses `target/gecko-audio`. For a local launch, set `MELLOW_GECKO` to the absolute path of `target/gecko-audio/linux/dist/firefox/firefox`.

```sh
MELLOW_GECKO_AUDIO=1 MELLOW_WITH_WEBKIT=1 scripts/linux-package.sh
# Refresh just the browser modules after a JavaScript change.
python3 helpers/gecko/compositor.py linux --audio --refresh
```

Extract the archive before testing. The [audio checks](../scripts/test-audio.sh) need bubblewrap, D-Bus, PipeWire, pipewire-pulse, WirePlumber, pactl, parec and FFmpeg with libvpx and libopus. The window test also uses the Sway tools from the [browser checks](#reproduce-the-checks). Both tests use a private PipeWire output and cannot reach the machine’s sound devices.

```sh
scripts/test-audio.sh /path/to/Mellow-Next
for engine in chromium gecko webkit; do
    scripts/test-audio.sh /path/to/Mellow-Next --window "$engine"
done
```

When testing Windows under Wine, add `--failure-frame "$out/failure.png"` to the `scripts/windows-ui.py` command to save a PNG of the private test display on failure. Set `out` to an existing directory and use a new filename.

### Compare Gecko with Chromium

The [pace benchmark](../scripts/pace.py) opens the same local pages in both engines at 1920 × 1080 and captures frames at the browser window, not the display. A colored ruler on the page encodes the scroll position, so a repeated or late image never counts as movement. It measures scrolling in touchpad steps and wheel notches, scrolling while a script keeps the page busy, clicks, typing, new tabs, page loads, a click right after a tab switch, and CPU time. `--idle 1` or `--idle 6` opens that many tabs, leaves them idle and measures the CPU time after 5, 30 and 120 seconds. Add `--caret` for a page with a blinking caret.

Use the Sway tools from the [browser checks](#reproduce-the-checks), a systemd user session and release builds of both helpers. Each engine runs in its own systemd scope, so the CPU time includes every process it starts.

```sh
export MELLOW_CEF_OSR="$PWD/target/cef/release/mellowcef"
export MELLOW_GECKO="$PWD/target/gecko-build/linux/dist/firefox/firefox"
python3 scripts/pace.py
python3 scripts/pace.py gecko --only scroll,answer --repeat 3
MELLOW_GECKO_WAYLAND=0 python3 scripts/pace.py gecko
python3 scripts/pace.py --linked chromium gecko ladybird
# A folder with gecko and cef from a Windows ZIP
python3 scripts/pace.py --windows /path/to/helpers
```

With `--linked`, each engine you name leads a comparison once. Each line is one pane on one page with one kind of input: its frame rate, its largest step back, how soon it started and how far it ended from the leading pane. Ladybird takes part if `MELLOW_LADYBIRD_BROWSER` and `MELLOW_LADYBIRD_RUNTIME` are set.

Without `--linked`, the parts for `--only` are `open`, `switch`, `scroll`, `busy`, `linked` and `answer`. The `linked` part scrolls an ordinary tab beside an open comparison pane. With `--linked`, they are `text`, `images` and `list`. Each run waits up to 45 seconds for a quiet machine and reports how busy the processors were. Set `MELLOW_PACE_WAIT` to wait longer. Another build on the same machine can halve every frame rate, so alternate between two builds and repeat. Set `MELLOW_PACE_SCALE` for another display scale.

### Measure an idle Linux window

Use the [Sway test setup](#check-full-screen-playback) with an extracted Linux build, D-Bus and GNOME Keyring. The [idle test](../scripts/idle-browser.py) opens static local pages in a temporary profile, waits four seconds and samples the window process and its Chromium helper. It then sends the Down key. The page waits 40 ms, changes color on the next animation frame and updates its title. The test waits for the compositor to report the new title and checks that the helper stayed alive.

```sh
export MELLOW_BIN=/path/to/Mellow-Next
python3 scripts/idle-browser.py --seconds 12 --pages 1
python3 scripts/idle-browser.py --seconds 12 --pages 8
```

Run each command three times. Compare `main_timeslices_per_s` from `/proc/PID/schedstat` and `process_cpu_ms_per_s` from `/proc/PID/stat`. The process total covers all its threads and excludes child processes. Other workloads can affect the measurements.

### Check full-screen playback

The [playback test](../scripts/video-smoke.py) uses FFmpeg with libvpx to generate a silent 1920 × 1080 VP9 clip. A row of black and white squares in the video encodes the frame number. The test samples those squares on the display and compares them with the player’s clock. A page can report that it’s playing even when the picture is frozen.

On Linux, point `MELLOW_BIN` at an extracted desktop build. Install Sway, swaymsg, wtype and grim. For [WebKit](#webkitgtk-on-linux), set `MELLOW_WEBKIT` to the packaged helper and install the matching runtime. For [GPU tests](#chromium-graphics-on-linux), set `MELLOW_TEST_RENDER_NODE` to your GPU’s render node and add `--gpu` to the Chromium or Gecko command.

```sh
export MELLOW_BIN=/path/to/Mellow-Next
export MELLOW_GECKO="$MELLOW_BIN/gecko/firefox"
python3 scripts/video-smoke.py --engine Chromium --fps 60
python3 scripts/video-smoke.py --engine Gecko --fps 60
MELLOW_WEBKIT="$MELLOW_BIN/webkit/mellow-webkit" python3 scripts/video-smoke.py --engine WebKit
```

For the Windows build, use the desktop ZIP and the [window test](../scripts/windows-ui.py) dependencies listed under [Windows and macOS](#windows-and-macos). Use system Wine for Gecko. To test Chromium with DXVK, set `MELLOW_TEST_RENDER_NODE` and add `--proton "$PROTON_FILES"`.

```sh
python3 scripts/windows-ui.py target/dist/Mellow-Next-Windows.zip --video Chromium --fps 60
python3 scripts/windows-ui.py target/dist/Mellow-Next-Windows.zip --video Gecko
```

Set `--fps` to 24, 30 or 60 and `--seconds` to a value from 5 through 30. By default the test starts one second after entering full screen and samples for eight seconds. It fails if the frame numbers run backwards, the picture stops advancing for more than half a second, the display falls more than half a second behind the playback clock or more than two samples are unreadable. Sampling can miss frames, so the count alone can’t measure the display’s refresh rate. Use the [audio checks](#linux-page-audio) to test sound separately.

### Gecko graphics on Linux

With [the Linux Gecko helper](#desktop-gecko) installed, set `MELLOW_ACCELERATED=shared` and `MELLOW_GECKO_RENDER_NODE=/dev/dri/renderD129` before launching Mellow Next. Use the render node for your GPU. Mellow Next tries to share GPU buffers for ordinary and passwordless isolated Spaces. Preview and protected Spaces keep using shared memory. Unset `MELLOW_GECKO_RENDER_NODE` and restart to turn off the Gecko experiment.

The [private compositor](../crates/wayland/src/display/graphics.rs) draws a test image on the GPU and reads it back before offering DMA-BUF to Gecko. If that check fails, it keeps using shared memory. To confirm a DMA-BUF import, set `MELLOW_GRAPHICS_TRACE=1` and look for `Wayland client DMA-BUF imported`.

Run the [graphics test](#chromium-graphics-on-linux) with `--gecko`. The test sets `MELLOW_ACCELERATED=shared` and copies `MELLOW_TEST_RENDER_NODE` to `MELLOW_GECKO_RENDER_NODE`.

```sh
export MELLOW_TEST_RENDER_NODE=/dev/dri/renderD129
scripts/desktop-lab.sh python3 scripts/graphics-smoke.py --gecko --validate --timings
unset MELLOW_TEST_RENDER_NODE
```

To check the first frame after a monitor change, run the two [canvas tests](../crates/host/tests/web/graphics.rs). Each cycle switches between 150%, 200%, 150% and 100% scale. One test uses a shared Gecko profile. The other uses a disposable process. `MELLOW_TEST_SCALE_CYCLES` accepts 1 to 128 and defaults to 4.

```sh
MELLOW_GECKO="$PWD/target/gecko-build/linux/dist/firefox/firefox" \
MELLOW_TEST_SCALE_CYCLES=128 cargo test --locked -p mellow-host --test web -- canvas_scale_changes --ignored --nocapture
```

### Test WebRender output from source

The optional [source build](../helpers/gecko/compositor.py) keeps the most recent completed WebRender frame for each headless window. This experiment runs on x86-64 Linux. It keeps the [native patch](../helpers/gecko/compositor/webrender.patch) and its build tree separate from the Gecko binaries in the Windows and Linux packages.

Use Mozilla’s [Linux build prerequisites](https://firefox-source-docs.mozilla.org/setup/linux_build.html) with Clang, LLD, Rust, NASM and cbindgen on PATH. The test machine used NASM 3.01 and cbindgen 0.29.4. The Windows target also needs LLVM-MinGW, WIDL and Wine. Keep the host compiler first on PATH. The builder checks the downloaded source and tools against their pinned hashes, then checks the process and WebAssembly sandbox settings. Allow room for the source archive, a second checkout and one object directory per target under `target/gecko-compositor`.

```sh
python3 helpers/gecko/compositor.py linux -j 10
export MELLOW_GECKO="$PWD/target/gecko-compositor/linux/dist/firefox/firefox"
MELLOW_GECKO_COMPOSITOR=1 scripts/desktop-lab.sh target/release/mellow-lab demo 2
unset MELLOW_GECKO

python3 helpers/gecko/compositor.py windows -j 10
python3 scripts/windows-smoke.py target/dist/Mellow-Next-Windows.zip --gecko-compositor --filter gecko
```

Run the builds one at a time. Use `--refresh` after JavaScript-only changes. When the native patch changes, reverse the previous patch in the disposable source checkout or start with a fresh build directory. The builder rejects a partial patch. The Windows test replaces Gecko only inside a temporary Wine prefix. This MinGW build omits WebRTC. Keep using the packaged renderer for microphone and camera tests.

To test Windows texture transfers, use the [graphics prerequisites](#windows-and-macos) below and a Proton distribution with DXVK. The [window test](../scripts/windows-ui.py) first opens a page in Gecko through the browser host. It checks wheel scrolling through the host before it attempts texture sharing. The test stops if the first launch fails. With `--gecko-textures`, it then samples Gecko’s animation at three sizes, tests a dropdown beside another animated page and checks wheel input in GPUI. Chromium sends ordinary pixels, so every texture import comes from Gecko.

```sh
MELLOW_TEST_RENDER_NODE=/dev/dri/renderD129 python3 scripts/windows-ui.py \
    target/dist/Mellow-Next-Windows.zip --proton /path/to/proton/files \
    --gecko-compositor --gecko-textures --wheel --scale 1.5
```

If Proton stops Gecko with `0xc0000005` on the first launch, `--allow-warm-start` lets the test report that failure and measure subsequent launches. The browser never retries the launch automatically.

To check the fallback on a system where DXVK cannot share textures, replace `--gecko-textures` with `--system-wine --expect-pixels`. Both engines must send pixels at all three sizes. The last step checks that the GPUI window logged one failed texture check and that both engines scrolled.

The source renderer uses software WebRender. On Windows, `MELLOW_GECKO_COMPOSITOR=1` with `MELLOW_GECKO_D3D11=1` lets the helper upload a frame to a new Direct3D texture and send a handle. The shell checks that the process belongs to the helper’s [Windows job](https://learn.microsoft.com/en-us/windows/win32/api/jobapi2/nf-jobapi2-isprocessinjob) before duplicating any handle. The helper holds at most three unacknowledged handles per profile. A full queue, a failed export or an open dropdown uses the pixel path. Preview and protected Spaces always use pixels. See the [test results and startup limitations](RESULTS.md#gecko-compositor-experiment).

### Check saved engine choices on Linux

Set `MELLOW_BIN` to the extracted Linux directory. Install the [display tools](#reproduce-the-checks) and, if the package includes `webkit`, WebKitGTK. Run `python3 scripts/linux-options-smoke.py` from the repository root. Add `--desktop target/release/mellow-desktop` to run a matching local build against the helpers in `MELLOW_BIN`.

The test opens a disposable profile on a private display, starting from the Chromium engine choice an earlier build saved. It signs in to a local page, restarts with the former `--chromium-ubo` option and expects the same sign-in. If the package includes WebKit, it turns that on through Finder and opens a page. It then removes the `cef` folder, points the browser to a helper elsewhere and checks that no request reaches the site.

### WebKitGTK on Linux

Install the development packages for GTK 4.18 or later and [WebKitGTK 6.0](https://webkitgtk.org/reference/webkitgtk/stable/) version 2.54.6 or later. The helper uses the distribution’s WebKitGTK libraries and sandbox. The build script compiles the pinned request filters before the first page opens.

```sh
scripts/webkit-lab.sh
MELLOW_WITH_WEBKIT=1 scripts/linux-package.sh
```

The first command builds the debug helper and runs the WebKit tests. For the [Linux WebKit checks](RESULTS.md#linux-webkit), build the pointer and input method examples and run these commands from the repository root with `MELLOW_BIN` pointing to the extracted `Mellow-Next` directory. Use the same private display tools as the other desktop checks below.

```sh
cargo build --locked -p mellow-wayland --example smoke-pointer --example smoke-ime
export MELLOW_WEBKIT="$MELLOW_BIN/webkit/mellow-webkit"
python3 scripts/browser-smoke.py --three-engines
python3 scripts/browser-smoke.py --webkit --preedit
python3 scripts/browser-smoke.py --webkit --fullscreen
python3 scripts/browser-smoke.py --webkit --downloads
python3 scripts/browser-smoke.py --webkit --uploads
python3 scripts/browser-smoke.py --webkit --tools
python3 scripts/browser-smoke.py --webkit --reader
scripts/webkit-sites.sh
```

The last command uses OpenSSL 3 and bubblewrap. It creates a temporary certificate for the HTTPS test site and trusts it only inside a private network and mount namespace. WebKitGTK needs HTTPS to save the test page’s Secure cookie, even on loopback.

The optional package contains the helper. Install WebKitGTK separately. Use `./Mellow-Next --webkit` to enable the helper in the extracted build.

### Ladybird

The personal Windows x64 ZIP includes [Ladybird in browser tabs](LADYBIRD.md#ladybird-on-windows). The linked comparison check on Windows uses the same browser as the packaged app.

For a standalone check on Linux, macOS or Windows, follow the [native check](LADYBIRD.md#native-check). You can also compare the [built-in trail guide](LADYBIRD.md#compare-the-built-in-trail-guide) with Chromium in a separate Mellow Next window. Both tests have run on Linux. Native Windows and macOS results are still open.

The [Ladybird lab](LADYBIRD.md) builds a separate engine helper. Run it on an x86-64 Linux host with unprivileged user namespaces. The lab tests only local pages and leaves saved browser profiles untouched. The later source snapshot also supports an [offline comparison with four engines](LADYBIRD.md#four-engines-in-one-window).

### Windows and macOS

**Windows x64** · Use the MSVC Rust toolchain, Visual Studio C++ tools, a Windows SDK with the DirectX shader compiler, CMake and Python. In a developer PowerShell, build the release executables, then start the demo with the bundled CEF sandbox bootstrap.

```powershell
cargo build --locked --release -p mellow-desktop -p mellow-lab -p mellow-relay
.\scripts\desktop-lab.ps1 .\target\release\mellow-lab.exe demo 2
```

The CEF helper is a DLL loaded by the matching bootstrap. Keep the manifest, libraries and locales together. Use the pinned minimal CEF distribution throughout. The [CEF bootstrap](https://github.com/chromiumembedded/cef/blob/89004482e7003e635a6178275ac8c294c1512103/libcef_dll/bootstrap/bootstrap_win.cc#L163-L187) checks the signatures of the launcher, host DLL and `chrome_elf.dll`. Mixing binaries from different distributions can stop Chromium from starting. The [ZIP packager](../scripts/windows-zip.py) checks the vendor binary hashes, sandbox ABI and browser protocol. To include Gecko, copy the complete `target/gecko-build/windows/dist/firefox` staging directory from the matching Linux build. Pass its path as `--gecko PATH` to the packager.

**Cross-build Windows x64 on Linux** · Put LLVM-MinGW on PATH and install `jq`. Set `GPUI_SHADERS_DIR` to the directory containing the 16 release `.cso` files produced by `gpui_renderer_d3d11` on Windows with the pinned GPUI sources. The [cross-build script](../scripts/windows-cross.sh) verifies each compiled shader in the linked executable. It downloads the pinned Windows CEF distribution, checks its SHA-256, links the browser helper and packages it alongside Gecko. To use a cached archive, set `MELLOW_WINDOWS_CEF_ARCHIVE` to the Windows x64 minimal archive. Use `MELLOW_DIST` to choose the output directory.

```sh
rustup target add x86_64-pc-windows-gnullvm wasm32-unknown-unknown
scripts/windows-cross.sh
```

The personal ZIP includes the relay tools, `Demo.cmd` and [Ladybird](LADYBIRD.md#build-or-test-the-windows-package). Extracting Ladybird requires Wine, Xvfb, xauth, Openbox and Pillow. Use `MELLOW_LADYBIRD_INSTALLER` for a cached installer or `MELLOW_LADYBIRD_DIR` for a matching extracted runtime. Set `MELLOW_WITH_LADYBIRD=0` to skip it. The ZIP has one Chromium, in `cef`, from the [pinned CEF](#move-to-a-new-cef). The [two-device test](TWO-DEVICE.md) and signed release builds omit Ladybird.

To run the Windows engine tests on Linux, install Wine with Wayland support, Sway and swaymsg. The [smoke test](../scripts/windows-smoke.py) builds the Windows host tests, starts a private Sway display and a fresh Wine prefix, extracts the ZIP and runs both Windows helpers against local pages. It skips the external HTTPS check. It does not launch the GPUI window.

```sh
python3 scripts/windows-smoke.py target/dist/Mellow-Next-Windows.zip
```

Use the desktop ZIP with `mellow-desktop.exe` to check playback under Wine. Install the [Linux sound test dependencies](#linux-page-audio), Xvfb, xauth, xdotool, xprop, xwininfo, Openbox and Pillow with XCB support. Install Wine’s PulseAudio driver. The test plays a local video in full screen, then mutes and unmutes the tab. It checks for silence after closing the tab.

```sh
scripts/test-audio.sh target/dist/Mellow-Next-Windows.zip --windows Chromium
scripts/test-audio.sh target/dist/Mellow-Next-Windows.zip --windows Gecko
```

To investigate a slow first page, run the [startup test](../crates/host/tests/startup.rs). Each launch starts a new helper. By default, odd launches use temporary site data and even launches use a new saved profile. To reuse one fresh saved profile for all launches, add `--reopen` to `windows-smoke.py` or set `MELLOW_TEST_REOPEN=1` for the Cargo test. The test removes the profile when it finishes.

To check dedicated helpers, which run a single page each, add `--dedicated` to `windows-smoke.py` or set `MELLOW_TEST_DEDICATED=1` for the Cargo test. Each helper starts with temporary site data and opens a single page. The profile preparation and dispatch times appear as `None`.

```sh
python3 scripts/windows-smoke.py target/dist/Mellow-Next-Windows.zip --starts 20

# Repeat under Wine’s X11 driver with Xvfb and Openbox
python3 scripts/windows-smoke.py target/dist/Mellow-Next-Windows.zip --x11 --starts 20

# Record Gecko first-page timing with dedicated helpers
python3 scripts/windows-smoke.py target/dist/Mellow-Next-Windows.zip --gecko-starts 20 --dedicated

# Relaunch Gecko with one saved profile
python3 scripts/windows-smoke.py target/dist/Mellow-Next-Windows.zip --gecko-starts 20 --reopen

# Linux or native Windows with MELLOW_CEF_OSR and MELLOW_GECKO set to the packaged helpers
MELLOW_TEST_STARTS=20 cargo test --locked -p mellow-host --test startup chromium_starts -- --ignored --nocapture
MELLOW_TEST_REOPEN=1 MELLOW_TEST_STARTS=20 cargo test --locked -p mellow-host --test startup gecko_starts -- --ignored --nocapture
```

Times are in milliseconds from launch. The test records the helper version, loopback request, committed address, title, first matching pixels and a signal from the page script. After two seconds it asks the helper and renderer to reply independently. A launch that is still loading at eight seconds counts as a failure. The test keeps collecting results for up to 30 seconds. The test never reloads a stalled page.

On Linux, [compare Gecko reopens of saved profiles](../crates/host/tests/web/saved_start.rs) with the packaged helper. With `MELLOW_GECKO` set to the packaged helper, run the test in a network namespace with only loopback so filter updates cannot affect the result. It uses four pairs of saved profiles in a temporary directory. In each pair, the first visit ends as soon as the checks pass in one profile and after 75 seconds in the other. The test reopens each profile three times. It reports when the local site received the request and when the host first received a frame with the page color. Each visit must load an ordinary script, block an ad script and hide the ad slot.

```sh
test_bin=$(cargo test --offline --locked -p mellow-host --features extension-tests --test web --no-run --message-format=json |
  jq -r 'select(.reason=="compiler-artifact" and .target.name=="web") | .executable // empty')
bwrap --die-with-parent --unshare-net --unshare-pid --ro-bind / / --dev /dev --proc /proc \
  --tmpfs /tmp --tmpfs /run --dir /tmp/home --setenv HOME /tmp/home --setenv TMPDIR /tmp \
  "$test_bin" --ignored --exact saved_start::gecko_saved_start --nocapture
```

**Windows graphics** · Set `$env:MELLOW_ACCELERATED = "1"` in PowerShell before starting Mellow Next to let Chromium use a supported GPU for ordinary and passwordless isolated tabs. Set it to `"shared"` to try Direct3D 11 texture sharing as well. Unset it to use the saved setting. Set it to `"0"` to force software rendering. Preview and protected Spaces keep using software rendering. The shell still uses Direct3D for its own window.

With sharing on, Chromium’s helper copies each [borrowed CEF texture](https://github.com/chromiumembedded/cef/blob/89004482e7003e635a6178275ac8c294c1512103/include/cef_render_handler.h) into a private texture before returning from the paint callback. GPUI imports that copy through a [shared handle](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_2/nf-dxgi1_2-idxgiresource1-createsharedhandle). Before either engine uses shared textures, a [disposable process](../crates/host/src/pipe/texture_probe.rs) sends a test pattern between two Direct3D devices and checks the pixels. If the process crashes, returns a failure or takes more than four seconds, both engines use the ordinary pixel path for the rest of the session. If Chromium and the shell use different GPUs, the shell can read the texture back on the source adapter. Set `MELLOW_GRAPHICS_TRACE=1` and capture standard error to log imports and fallbacks.

On Linux, the [window test](../scripts/windows-ui.py) runs the desktop ZIP in its own Wine prefix with DirectComposition off. It needs Sway, Xvfb, xauth, xprop, xwininfo, xdotool, Openbox and Pillow with XCB support. The first command checks the software fallback in Wine. It also checks [web link registration](https://learn.microsoft.com/en-us/windows/win32/shell/default-programs) and removal in a disposable registry. `--engine-checks` runs the packaged engine checks. `--wheel` checks wheel scrolling at 150% in both engines. `--menu` opens tab and folder menus from the keyboard at 150%. Shift+F10 must leave the Rename sheet open. `--typing` types in new and older tabs without clicking the page. The text must still reach the page after a dropdown, Finder or a comparison closes, or after a canceled download. `--following` opens a comparison. The other pane must repeat a cookie choice, but not other clicks or an agreement to terms. Mirroring must ask first. `--tools` opens Chromium Developer Tools four times. After three closes from the browser, it clicks the tools window and closes it with Ctrl+W. Each time, Ctrl+L must still work in the browser. Do not combine `--menu` with `--wheel`, `--login`, `--linked` or `--device-sites`. `--system-wine --wheel` and `--system-wine --menu` repeat those checks with system Wine and DXVK for the shell. `--system-wine` needs `--proton` and one of `--wheel`, `--menu`, `--linked`, `--login` or `--device-sites`. `--system-wine --login` and `--system-wine --linked` check sign-in mode and linked input in both engines. The two `--device-sites` runs check a long Windows data path, ordinary and isolated sign-ins, locking, a restart and clearing site data. The last command runs the accelerated Chromium check under Proton. The GPU checks need Xwayland, a GPU render node and a Proton distribution with DXVK. Choose the render node and Proton files directory for the machine.

```sh
python3 scripts/windows-ui.py target/dist/Mellow-Next-Windows.zip --registration
python3 scripts/windows-ui.py target/dist/Mellow-Next-Windows.zip --engine-checks --scale 1.5
python3 scripts/windows-ui.py target/dist/Mellow-Next-Windows.zip --wheel --scale 1.5
python3 scripts/windows-ui.py target/dist/Mellow-Next-Windows.zip --menu --scale 1.5
python3 scripts/windows-ui.py target/dist/Mellow-Next-Windows.zip --typing
python3 scripts/windows-ui.py target/dist/Mellow-Next-Windows.zip --following
python3 scripts/windows-ui.py target/dist/Mellow-Next-Windows.zip --tools --scale 1.5
MELLOW_TEST_RENDER_NODE=/dev/dri/renderD129 python3 scripts/windows-ui.py \
    target/dist/Mellow-Next-Windows.zip --proton /path/to/proton/files --scale 1.5 --system-wine --wheel
MELLOW_TEST_RENDER_NODE=/dev/dri/renderD129 python3 scripts/windows-ui.py \
    target/dist/Mellow-Next-Windows.zip --proton /path/to/proton/files --scale 1.5 --system-wine --menu
MELLOW_TEST_RENDER_NODE=/dev/dri/renderD129 python3 scripts/windows-ui.py \
    target/dist/Mellow-Next-Windows.zip --proton /path/to/proton/files --scale 1.5 --system-wine --login
MELLOW_TEST_RENDER_NODE=/dev/dri/renderD129 python3 scripts/windows-ui.py \
    target/dist/Mellow-Next-Windows.zip --proton /path/to/proton/files --scale 1.5 --system-wine --linked
MELLOW_TEST_RENDER_NODE=/dev/dri/renderD129 python3 scripts/windows-ui.py \
    target/dist/Mellow-Next-Windows.zip --proton /path/to/proton/files --scale 1.5 --system-wine --device-sites Chromium
MELLOW_TEST_RENDER_NODE=/dev/dri/renderD129 python3 scripts/windows-ui.py \
    target/dist/Mellow-Next-Windows.zip --proton /path/to/proton/files --scale 1.5 --system-wine --device-sites Gecko
MELLOW_TEST_RENDER_NODE=/dev/dri/renderD129 python3 scripts/windows-ui.py \
    target/dist/Mellow-Next-Windows.zip --proton /path/to/proton/files --scale 1.5
```

**macOS** · Use macOS 14 or newer with Xcode, its command line tools, CMake, Ninja, Python 3.9 or newer and Rustup. For Gecko, install the [Mac build prerequisites](https://firefox-source-docs.mozilla.org/setup/macos_build.html), Python 3.11+, Node.js, rsync and 7-Zip, and run `rustup target add wasm32-unknown-unknown`. Build the private app with both engines by running

```sh
MELLOW_WITH_GECKO=1 scripts/desktop-lab.sh scripts/macos-app.sh
```

Omit `MELLOW_WITH_GECKO` to build with Chromium only. Run `scripts/macos-app.sh` directly for a sidebar test without the engines. The [Chromium builder](../scripts/macos-cef.py) uses the release binaries and framework from one Cargo build. The builder checks each architecture and signs the libraries, [versioned framework](https://github.com/chromiumembedded/cef/blob/89004482e7003e635a6178275ac8c294c1512103/cmake/cef_macros.cmake.in#L219-L241) and helpers before signing the Chromium app. `scripts/macos-app.sh` verifies the copied Chromium app, signs the finished app and prints its path. Use that path in the first line below. Run these checks in Terminal before trying a two-window demo.

```sh
app="/path/to/Mellow Next.app"
codesign --verify --deep --strict "$app"
(
    export MELLOW_CEF_OSR="$app/Contents/Helpers/mellowcef.app/Contents/MacOS/mellowcef"
    export MELLOW_GECKO="$app/Contents/Helpers/Mellow Gecko.app/Contents/MacOS/firefox"
    cargo test --locked -p mellow-host --test web -- --ignored --skip https_document --skip browser_native_tools --skip browser_animation --skip browser_capture_consent --test-threads 2
)
"$app/Contents/MacOS/mellow-lab" demo 2
```

The [pinned disk image](https://archive.mozilla.org/pub/firefox/releases/162.0.2/mac/en-US/) provides the Intel and Apple Silicon binaries. The [builder](../helpers/gecko/build.py) verifies the image against its pinned [SHA-512 digest](https://archive.mozilla.org/pub/firefox/releases/162.0.2/SHA512SUMS) and stages a private renderer without the Firefox updater. Only Mellow Next registers for web links. The [inside-out signing order](https://developer.apple.com/library/archive/technotes/tn2206/_index.html) uses local ad hoc signatures. On an Apple Silicon Mac, the locally signed app passed the renderer checks and drew Chromium, Gecko and WebKit side by side. Distribution signing and notarization still need separate checks.


### Optional 1Password helper

By default, the desktop builds omit the helper and need no Go toolchain. [Manual sign-in mode](BROWSER.md#try-a-desktop-password-manager) stays available. For a **local test build only**, use Go 1.25.14 with the modules in [go.sum](../helpers/passwords/go.sum) already cached. Linux and macOS need a native C compiler for cgo. Windows x64 builds with cgo off. The helper build runs offline.

Run the pin check first, then the packaging command for your target. Use a fresh output directory and keep it separate from downloads and releases.

```sh
python3 scripts/engine_updates.py --passwords
MELLOW_WITH_PASSWORDS=1 MELLOW_DIST="$PWD/target/local-test" scripts/linux-package.sh
MELLOW_WITH_PASSWORDS=1 MELLOW_DIST="$PWD/target/local-test" scripts/windows-cross.sh
MELLOW_WITH_PASSWORDS=1 MELLOW_WITH_GECKO=1 scripts/desktop-lab.sh scripts/macos-app.sh
```

| Target | Helper beside the desktop executable | Notices |
|---|---|---|
| Linux x64 | `Mellow-Next/mellow-passwords` | `Mellow-Next/credits/1password.txt` |
| Windows x64 | `mellow-passwords.exe` | `credits/1password.txt` |
| Mac, Apple silicon or Intel | `Contents/MacOS/mellow-passwords` | `Contents/Resources/Credits/1password.txt` |

The [builder](../helpers/passwords/build.sh) also targets Linux ARM64. There’s no ARM64 Linux browser package here. On Mac, build one architecture at a time. The packager checks the helper slice and signs it locally before signing the app. Use the Linux compatibility build to check ELF dependencies against the Debian 12 baseline.

`MELLOW_WITH_PASSWORDS=1 python3 scripts/package-check.py WINDOWS_ZIP LINUX_TAR_GZ` requires the helper in both archives. Without the flag, the helper is optional. The check still verifies any copy it finds. It reads the embedded version string and Go build information without running the helper. It checks the protocol, desktop build tag, cgo setting, architecture, toolchain, SDK checksum and notices. It prints the helper’s SHA-256 and checks a 9 MB budget using level 4 deflate for the helper and notices. Measure the actual package size difference again after signing.

Keep the [pins](../scripts/engine_updates.json), Go module files, connector versions and dependency notices in step. On an SDK or toolchain change, review compatibility and security advisories, rerun the offline checks and rebuild every target. Run automated sign-in tests only with the isolated fake connector. Never run the packaged helper against an account in automation.

### Before distribution

Keep the helper out of trial downloads, preview and stable updates, and final release packages. Distribution requires a separate owner decision. Before reconsidering it, verify the installed app and helper identities, approval prompts, library loading and signing on each target. Stop on any unexplained identity, unexpected prompt, data leak, wrong destination or uncertain write. Keep updates to existing logins disabled until conflict detection and preservation of every field are proven.

Review the current [API and SDK terms](https://1password.com/legal/api-sdk-terms-of-service), open-source notices, branding and limits on competing functionality, including password generation. Keep SDK object code inside the application package. Review enforceable end-user terms covering support, warranties, component restrictions, third-party status and liability. Check the privacy notice against actual data use, retention of website hints, deletion, disconnection and possible SDK reporting. The [help page](1PASSWORD.md) alone doesn’t cover these obligations.

**Incident response** · The release owner coordinates incident response. For a suspected vulnerability, unauthorized access or disclosure, stop distribution and disable the affected integration. In a private incident log, record the time of discovery, the affected builds and platforms, and the impact. Keep credentials, account names, site details and raw errors out of reports. Alert the release owner immediately. The release owner assesses the incident and arranges any required notification to 1Password promptly, within 24 hours of awareness. Track containment and remediation, repeat the checks for the affected builds and obtain owner approval before resuming distribution.

### Filter lists in the packages

Every package carries the folders `resources/lists` and `resources/ublock` of this checkout, with their licences. The [packaging scripts](../scripts/blocker_files.py) put them in `blocking` next to `mellow-desktop`, or in `Contents/Resources/blocking` of the Mac app. The Android app has the same files under `assets/blocking`. The release checks compare each file with the checkout and the scriptlet library with its pin.

The [offline package check](../scripts/package-blocking-smoke.py) uses only loopback. The `linux-lists` and `windows-lists` suites open a local page in Chromium and Gecko. Each engine must run the control script and block both trackers before they reach the server. On Linux, the check also runs a temporary copy without the lists and verifies that neither engine requests the page.

```sh
python3 scripts/release_check.py --suite linux-lists --suite windows-lists
```

### Move to a new CEF

Chromium comes from [CEF](https://cef-builds.spotifycdn.com/index.html) through the [`cef` crate](https://crates.io/crates/cef). Two places name the version: `helpers/cef/Cargo.toml` and [`helpers/cef/sdk.json`](../helpers/cef/sdk.json). The scripts, the Windows helper and the [engine update workflow](UPDATES.md#which-chromium-to-follow) read it there. Wait until CEF has a **stable** build for Linux x64, Windows x64 and both Mac processors, and a release of the `cef` crate for that build. Then run this with the crate version:

```sh
python3 scripts/cef_sdk.py 158.1.1
```

**Before you move, existing site data must be safe.** Chromium can keep local storage and IndexedDB as LevelDB or as SQLite, and some profiles have SQLite files from an early patched Chromium. A Chromium that reads only one of the two drops the other on first open, and no older version can bring it back. The script reads the two settings in the source of the new Chromium and refuses the move unless both kinds of existing data stay readable. Never work around that refusal. First convert the affected profiles in a build that still reads both, through the engine’s own storage APIs, and release that build. Chromium 158 needs the features `DomStorageSqliteNewDatabases` and `IdbSqliteOnDiskRollout` for this, which the helper turns on. Chromium 160 keeps both kinds by default.

The [script](../scripts/cef_sdk.py) changes the crate version and the lockfile, finds the matching build in the CEF index and downloads the Linux and Windows archives. It checks them against the index and records their SHA-256 digests. It also records the digest of every Windows file in the package, and the commit number and sandbox hash that the Windows helper checks. If anything doesn’t match, it changes nothing. Then follow these steps:

1. Run `python3 -m unittest scripts.tests.test_cef_sdk scripts.tests.test_windows_zip scripts.tests.test_release_linux`.
2. Build the helper with `scripts/desktop-lab.sh true`. A new CEF can rename or change functions that `helpers/cef/src` uses.
3. If the Windows ZIP reports an unexpected or missing Chromium file, compare the archive with `WINDOWS` in `scripts/cef_sdk.py` and with the file list in `scripts/linux-package.sh`.
4. Update the Chromium versions in these tests: `crates/host/tests/web.rs`, `crates/host/tests/web/patch.rs` and the fixture in `scripts/tests/release_patch.py`. The previous CEF becomes the earlier version in the upgrade test.
5. Build the [Linux package](#desktop) and the Windows ZIP. Run their engine and window checks and the [upgrade test](UPDATES.md#check-both-engine-upgrades).
6. Run the [profile check](UPDATES.md#check-profiles-from-published-builds) against **every** published package that is still in use. Don’t publish unless it passes on Linux and Windows.
7. Start the **macos** and **windows** jobs on GitHub. Open the Mac app on a Mac.

A profile that a newer Chromium has opened no longer opens in an older one. Keep a copy of the browser data folder before you try a new CEF on it.

### Mac WebKit tabs

The [optional Mac tab build](APPLE.md#try-webkit-in-tabs-and-splits) mounts a native WKWebView in each WebKit pane. AppKit handles selection, scrolling and text input. A switch keeps the previous engine until the new one reports a version, commits a GET and renders a one-point snapshot. Mellow discards the snapshot immediately.

The tab check creates two fresh named stores and a temporary one. It verifies that a live tab prevents deletion, that sibling tabs share a session and that separate Spaces keep their own cookies and storage. It also checks the renderer response, filtering setup, an in-page address change and rejection of an insecure address. The check runs without a window. Verify visible input and locking separately.

### Mac WebKit site data

The [site data check](APPLE.md#check-webkit-site-data) runs in the same optional build as the comparison. Two processes take turns serving the same page on the same local port. If either process can’t bind the port, the test stops. A different port would change the origin.

The first process checks a reload, new tabs and two disposable Preview stores. The second checks all three saved stores for a persistent cookie, local storage and an IndexedDB entry. It also checks that session cookies and session storage are gone. After deleting one [named WebKit store](https://webkit.org/blog/14423/building-profiles-with-new-webkit-api/), it opens a new store with the same identifier to catch any leftover data. The command takes no profile names or URLs. A crash in the parent process can leave test data on disk.

### Mac WebKit comparison

On macOS 14 or newer, add the experimental WebKit pane to a local Mac build. The following example includes Gecko. Leave out `MELLOW_WITH_GECKO=1` for Chromium and WebKit only.

```sh
MELLOW_WITH_WEBKIT=1 MELLOW_WITH_GECKO=1 scripts/desktop-lab.sh scripts/macos-app.sh
app="/path/to/Mellow Next.app"
for zoom in 100 125 200; do
    "$app/Contents/MacOS/mellow-desktop" --check-webkit-comparison Chromium,WebKit "$zoom" || exit 1
done
```

If the build includes Gecko, repeat with `WebKit,Gecko` and `WebKit,Chromium,Gecko`. The first engine listed starts the test. Before any engine takes input, the app checks that each captured frame has the expected size and shows a blue marker in the top-left corner and an orange marker in the bottom-left corner. Each pane must record exactly one click per round and exactly one trusted wheel event for each scroll step. The lists must also agree on the scroll position. The test stops on a mismatch. Use a display wide enough to see the guide in each pane. This command accepts only the built-in page.

On a Mac, also check the pointer and trackpad by hand. Verify that one click on each control counts once, the sidebar can cover the page and a second comparison starts with no cookies from the first. Check that the page stays blank until WebKit installs the content rules. Test both a fresh build and a second launch with cached content rules.

## Mobile

**Android** · On Linux or macOS use JDK 21, the Android SDK platform 37.2, build tools and NDK 29.0.14206865. Set `ANDROID_HOME` to the SDK root. Gradle generates the Kotlin bindings and packages the shared Rust core for each supported architecture.

```sh
rustup target add aarch64-linux-android x86_64-linux-android wasm32-unknown-unknown
android/gradlew -p android :app:assembleDebug :app:testDebugUnitTest :app:lintDebug
```

The debug APK is `android/app/build/outputs/apk/debug/app-debug.apk`. It uses `app.mellownext` and supports ARM64 and x86-64 on Android 8 or later. Some engine checks require a current System WebView. A trial APK is ARM64 only and uses a separate application ID for each test. The tests use Robolectric native graphics. Set `-PmellowScreens=/absolute/output/path` on the Gradle invocation to save the Compose test views. Run the unit tests on Java 21 or later.

### Android site data on a device

The [Mellow Checks app](HARDWARE.md#check-android-site-data) and the [instrumented tests](../android/app/src/deviceCheck/kotlin/app/mellownext/lab/SiteDataInstrumentedTest.kt) use a separate application ID, `app.mellownext.checks`, and a local test site. Leave `MELLOW_TRIAL` and the `MELLOW_RELEASE_*` variables unset. The first command builds both APKs. Install just `android/app/build/checks/outputs/apk/debug/app-debug.apk` to run the checks on a phone without USB debugging. The second command runs the instrumented tests on connected test devices.

```sh
android/gradlew -p android -PmellowDeviceTests=true :app:assembleDebug :app:assembleDebugAndroidTest
android/gradlew -p android -PmellowDeviceTests=true :app:connectedDebugAndroidTest
```

The [same 16 visits](../android/app/src/deviceCheck/shared/app/mellownext/lab/StorageTrial.kt) run on the JVM to check which store each visit uses. On Android each engine also opens the pages, reloads them and reports which site data it could read. The Chromium test skips devices without [named WebView profiles](https://developer.android.com/reference/androidx/webkit/ProfileStore). The GeckoView test expects a new private context after locking an isolated Space. It checks that the navigation extension reads the sample icon in ordinary tabs and skips isolated tabs. Reports go to `android/app/build/checks/reports/androidTests`. Remove the test app when you’re done to discard its WebView and GeckoView data.

The [restart check](HARDWARE.md#check-android-site-data-after-a-restart) runs in Mellow Checks. The second launch binds the original loopback port to keep the same origin. Only a new process can use the saved test, and it can use it once. The [JVM tests](../android/app/src/test/java/app/mellownext/lab/RestartStorageTest.kt) cover cancellation, Chromium missing on the second launch and an Activity that reopens in the same process.

The [uBlock Origin check](HARDWARE.md#check-android-ublock-origin) uses the same [local page](../crates/probe/src/filter.html) as the Linux [engine tests](../crates/host/tests/web/filter_probe.rs). Mellow Next and Mellow Checks wait for GeckoView’s extension startup callback before sending the first request with uBlock Origin enabled. The local server counts the requests that actually arrive. Run the desktop tests from the project root with the helpers from the extracted Linux package. The unfiltered first-page run uses Chromium.

```sh
export MELLOW_CEF_OSR="$MELLOW_BIN/cef/mellowcef"
export MELLOW_GECKO="$MELLOW_BIN/gecko/firefox"
cargo test --locked -p mellow-host --features extension-tests --test web filter_probe:: -- --ignored --nocapture
```

The [linked input test](../android/app/src/deviceCheck/kotlin/app/mellownext/lab/LinkedInputInstrumentedTest.kt) runs the same [tap and swipe sequence](../android/app/src/deviceCheck/shared/app/mellownext/lab/GestureTrial.kt) as **Mellow Checks**. It needs a WebView with named profiles and [JavaScript injection in a separate world](https://developer.android.com/reference/androidx/webkit/WebViewFeature#JS_INJECTION_IN_FRAME_AND_WORLD). The [JVM test](../android/app/src/test/java/app/mellownext/lab/GestureTrialTest.kt) uses simulated page responses. The [desktop test](../crates/host/tests/web/comparison.rs) exercises the real page with mouse input in Chromium and Gecko.

### The Gecko surface on Android

Ordinary Gecko pages draw on a `SurfaceView`, which goes to the screen without an extra copy. Comparisons, Preview, isolated Spaces, protected Spaces and a page that loads behind the one it will replace keep a `TextureView`, because the app reads, hides or fades those as part of its own window. Android 11 and earlier always use a `TextureView`. With **Faster Gecko drawing** off in Settings, new tabs use a `TextureView` too. `FASTER_GECKO` in [BrowserProfiles.kt](../android/app/src/main/java/app/mellownext/lab/BrowserProfiles.kt) sets the default.

The [surface checks](../android/app/src/deviceCheck/browser/kotlin/app/mellownext/lab/GeckoSurfaceInstrumentedTest.kt) open the real browser with pages in plain colors and check screenshots. They cover the sidebar, Spaces, a split and its divider, folding and rotating, full-screen video, the keyboard, tab switches, Recents, a protected Space, Preview and **Compare pixels**. Run them on an emulator. They change its screen size and keyboard setting. Their app has its own ID, `app.mellownext.checks.browser`. Mellow Checks never contains the browser.

```sh
android/gradlew -p android -PmellowDeviceTests=browser :app:connectedDebugAndroidTest
```

Add `-Pandroid.testInstrumentationRunnerArguments.fasterGecko=false` to check the `TextureView`. The screenshots go to `android/app/build/browser-checks/outputs/connected_android_test_additional_output`.

### Apple builds

The [iOS Simulator checks](../.github/workflows/ios-simulator.yml) use Apple Silicon by default. To test on an Intel Mac, open **Actions → iOS Simulator checks → Run workflow**, set **Mac processor** to **Intel** and start the run. Both choices use standard GitHub-hosted runners and test one iPhone Simulator. On a Mac, `scripts/test-ios-simulator.sh` selects the matching Rust target and Xcode architecture. The script restarts the Simulator before each of the two tests. If the site check fails, it runs once more, and the job summary shows the first failure. A second failure fails the job.

If the restart check fails intermittently, open **Actions → iOS Simulator checks → Run workflow**, select **Repeat the WebKit test five times** and start the run. After both UI tests pass, Xcode runs the WebKit test up to five more times with fresh test stores and stops on the first failure. On a Mac, run `scripts/test-ios-simulator.sh build` followed by `scripts/test-ios-simulator.sh repeat-sites` to repeat just the WebKit test.

**iOS and iPadOS** · Use Xcode 16.3 or later with the iOS 18.4 SDK or newer. Run `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`. On an Intel Mac, also add `x86_64-apple-ios`. Open `ios/MellowNext.xcodeproj`, select the **MellowNext** scheme, choose an iPhone, iPad or Simulator destination and build for iOS 17 or later. For a physical device, choose your signing team and a unique bundle identifier. A [Personal Team](APPLE.md#iphone-or-ipad) works for short tests. For the Simulator, leave the team blank. Run `scripts/test-ios-simulator.sh` on a Mac with an installed iPhone Simulator to build **Mellow Next** and **Mellow Checks**, then run both [UI tests](APPLE.md#run-the-simulator-tests). The first build generates Swift bindings, a module map and the Rust static library.

**Prepare the Apple downloads** · The [Xcode kit](APPLE.md) uses the same Swift sources as the development project. Install all three Rust iOS targets, the native compilers for those targets, Python 3.10+ and Ruby with the `xcodeproj` gem. Run `scripts/apple-kit.py` from a Git checkout. On macOS, install the command line tools. On Linux, provide Darwin headers for Clang and install LLVM’s `llvm-objdump`, `llvm-lipo` and `llvm-nm`.

The script packages the current commit. It compiles each static library from that same source, [checks its platform and architecture](https://developer.apple.com/documentation/xcode/creating-a-multiplatform-binary-framework-bundle) and checks the exported Swift bindings. The project selects the device or simulator library at build time. The two simulator slices share an archive. Look in `target/dist/apple` for both ZIPs. To include them in the personal downloads, pass that directory as the fifth argument to `scripts/prepare-personal.sh`. Restart the trial server between sessions so the download page offers the new files.

### Check both bindings on one host

With Swift, JDK 21 and the Android prerequisites available, run `scripts/test-interop.sh`. It compiles and runs the Swift smoke test, then uses Kotlin and Swift clients to check pairing, offline edits and split changes. A [five-client test](../android/app/src/test/java/app/mellownext/lab/SpaceInteropTest.kt) starts a separate relay over direct TLS and simulates a 100–150 ms round trip for each client. It checks that edits still arrive while a protected Space is locked and after it is unlocked. It also checks both choices for conflicting tab names. The Kotlin client keeps the current name in an ordinary Space. The Swift client reapplies its own name in an isolated Space. A separate group undo test takes a Swift client offline before a Kotlin client closes a three-pane split. Swift reopens the group after reconnecting, then closes it again. The second Kotlin client reopens it. Finally all three clients reopen the same group independently. Two of them are offline. After reconnecting, they must agree on one split with three tabs and the same divider positions. These tests exercise the language bindings separately from the native views.

## Signed releases

Follow [Check a signed release](UPDATES.md) to verify personal packages, test the desktop and Android update menus or run the offline engine upgrade checks. Run those checks separately from packaging.

## Reproduce the checks

Use the Linux desktop build above for the browser checks. The two-window smoke test also needs the display tools listed below.

```sh
cargo fmt --all --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
CARGO_TARGET_DIR="$PWD/target/cef" CEF_PATH="$PWD/target/cef/sdk" cargo test --locked --manifest-path helpers/cef/Cargo.toml
node --test scripts/tests/navigation.test.js scripts/tests/comparison.test.js scripts/tests/comparison-record.test.js
python3 -B -m unittest discover -s scripts/tests
scripts/desktop-lab.sh cargo test --locked -p mellow-host --lib chromium_temporary_components -- --ignored
scripts/desktop-lab.sh cargo test --locked -p mellow-host --test engines -- --ignored --nocapture
scripts/desktop-lab.sh cargo test --locked -p mellow-host --test web -- --ignored --skip https_document --skip browser_native_tools --skip browser_animation --test-threads 6
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --mixed
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --switcher
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --history
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --cached-draft
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --finder-reorder
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --address-close
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --new-tab-space
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --form-redirect
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --form-redirect --mixed
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --offline
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --sidebar-timing
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --zen-pair --mixed
cargo build --locked -p mellow-wayland --example smoke-pointer --example smoke-ime
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --preedit
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --mixed --preedit
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --engine-checks
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --profile-rollback
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --mixed --profile-rollback
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --reader
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --mixed --reader
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --organize
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --groups
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --groups --mixed --undo-on-peer
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --groups --stale-move
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --engine-inheritance
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --linked
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --mixed --linked
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --linked-history
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --mixed --linked-history
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --retry-pane Chromium
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --retry-pane Gecko --mixed
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --fullscreen
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --links
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --cleanup
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --login
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --mixed --login
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --capture
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --mixed --capture
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --uploads
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --dialogs
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --downloads
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --persistent
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --device-sites
scripts/desktop-lab.sh python3 scripts/browser-smoke.py --mixed --device-sites
for mode in history cached-draft finder-reorder address-close new-tab-space offline switcher organize groups fullscreen links cleanup uploads dialogs downloads tools incoming zen zen-private large isolated protected stall storage persistent; do
    scripts/desktop-lab.sh python3 scripts/browser-smoke.py --mixed --"$mode"
done
```

The `--retry-pane` runs stop a single test renderer after both panes have entered the sample text. The check looks for one new request to the starting address. It verifies that the surviving process keeps its edit, the replacement starts with an empty field and input stays linked. Add or remove `--mixed` to change which engine leads.

The `--linked` runs open a disposable Chromium and Gecko pair. They check a hover, a click, a route change, a drag, a nested scroll, a change of leading engine and a deliberate mismatch that must not pause input. They also load the [Lake trail](TWO-DEVICE.md#try-linked-input) assets in both engines and check that each records exactly one click. The test injects local counters into its own loopback copy. The page on the download server has no reporting code.

The `--linked-history` runs delay one engine’s page load and send Tab and Down while it is still loading. After the page loads, one linked click adds an entry to each engine’s history. Back and Forward should move both panes while input is linked and only the selected pane while it is separate. The test also cancels Back when the page has an unsaved edit, then tries Back again and confirms. At the end, **History** should list only the original tab. Use `--mixed` to start with Gecko leading.

The `--groups` runs select nonadjacent tabs and move them into a nested folder. They also check the order of the tabs and the shape of the split on the other device. Add `--undo-on-peer` to reopen the group from the second window. The first window should keep the draft from the original split.

Run `--groups --stale-move` separately. One window leaves **Move to…** open while the other splits the tab or moves it into a folder. The first window must reject the old choice and accept a fresh one. `--groups` also checks **Split with…** after a peer swaps panes.

Use `--engine-inheritance` with both Chromium and Gecko installed. The two windows check the global default, a Space default and a tab override through a move, reload and restart.

The `--fullscreen` runs play a muted local video in a split, first on its own page and then in a frame from another origin. They check the compositor’s full-screen flag and the pixels at the screen edges during playback, then check that Escape or the player’s controls restore both panes. Opening a link in Preview should end full screen. Dismissing Preview should restore the split. On a second virtual display, the second window changes the address and then closes the tab during another video. Both actions should end full screen and leave the other pane loaded.

The `--sidebar-timing` test needs Tesseract with English data. On a private relay with direct TLS, two browsers take turns renaming a tab. The test reads the result in each window and checks that a covered sidebar waits to reply and a stopped check sends nothing. Add `--mixed` to run the test with Gecko.

The `--form-redirect` test submits a booking form in one of two windows. Only that window should load the receipt, change its address and reload the page. After the page changes the address again, the second window should still show the booking form. Both windows should open the next link. Run it with Chromium. Use `--mixed` for Gecko or `--webkit` for WebKitGTK.

The `--history` runs follow a form through `pushState` and `replaceState`, a remote close and undo in both windows. `--cached-draft` is a separate mode. After Back restores a draft, the other device closes the tab and the draft should stay in **Recovered on this device**. Do not combine `--cached-draft` with `--history`. Use `--mixed --cached-draft` for Gecko.

The `--finder-reorder` check highlights a Finder result, then lets the other device rename or close that tab. Enter should open the renamed tab. After a close, Enter should open nothing. `--address-close` leaves Ctrl+L open on one split pane while the other device closes that pane. Submitting the address should open a new tab and keep the remaining pane’s draft. The test also stops a renderer and makes the local database reject a save. Completing the address and pressing Enter again should load it once. `--new-tab-space` starts a new tab in one Space, then the other device moves the tab you were viewing. The new tab should stay in the original Space. Each of these three accepts `--mixed` for Gecko. None of these three checks runs with `--webkit`.

The `--offline` runs pause sync in one window and navigate the same tab in both. They verify the previous page’s Back history, the winning address and the number of page requests before and after restoring the last offline address. They then rename the same tab in both windows, cancel the first review and apply the local name on the second attempt. Both windows must update without fetching another page. The last part creates a split independently in each window, with the tabs in opposite orders. Choosing the local layout must put the panes in the same order in both windows without reloading either page.

The Android checks exercise the [WebView navigation callbacks](https://developer.android.com/reference/androidx/webkit/Navigation) and controlled [Activity recreation](https://developer.android.com/guide/topics/resources/runtime-changes). The iOS app checks [WebKit’s current URL](https://developer.apple.com/documentation/webkit/wkwebview/url) against the live document before sharing a change within that document. Verify the Android and iOS behavior on real devices, including a form that changes its address after a POST.

The `--cleanup` runs terminate one browser with its page helper suspended, then restart it alongside a signed-in peer. They check the remaining profile locks and close an isolated Space and a standalone Preview. To check GPU shutdown on a Linux Vulkan adapter, run `cargo test --locked -p mellow-desktop --test renderer_lifetime -- --ignored`.

The `--uploads` runs require `dbus-daemon` and PyGObject with Gio. A [file picker on an isolated session bus](../scripts/tests/file_chooser.py) returns disposable files to the real browser window. The test cancels at each step, shares one file and then two, and closes the tab remotely while the picker is open. The [engine tests](../crates/host/tests/web/uploads.rs) verify the received bytes.

The `--profile-rollback` test uses Tesseract and `smoke-pointer`. It writes a newer version into a temporary profile, checks that the page does not load and chooses the other engine. With `--mixed` it starts with Gecko. The [upgrade test](UPDATES.md#check-both-engine-upgrades) repeats the refusal with two real releases of each engine.

The `--engine-checks` test uses Tesseract and `wl-paste` on a private display. It cancels the checks, retries while a page stays open, closes the menu and opens it again to copy the results. For a run with no window and no saved browser profile, use `mellow-desktop --check-engines`. The process exits with a nonzero status if it finds no engines or any check fails. To include WebKit from the Linux package, run `./Mellow-Next --webkit --check-engines`.

The `--preedit` check uses a [test input method](../crates/wayland/examples/smoke-ime.rs) on the private Sway display. It composes Japanese text in a real page, converts a phrase, cancels a composition and commits a single Latin character. The test checks that the original field keeps the text when Finder opens and ignores a late result when focus returns to the page. Use `--mixed --preedit` for Gecko.

The `--reader` check needs AT-SPI 2, PyGObject with Atspi and Gio, `gdbus` and `dbus-daemon`. The [test client](../scripts/reader_test.py) starts its own accessibility bus on the private display. It reads a page in a protected Space, activates a button, moves focus by keyboard and toggles a checkbox through AT-SPI. It also checks that the page disappears from the accessibility tree when you open Finder, switch Spaces or lock the Space. On Chromium and Gecko it then follows keyboard highlight in Finder, Settings, a folder menu and the tab menu, including Enter after the other device changes the tab menu. `--webkit --reader` and `--ladybird --reader` stop after the page checks. Use `--mixed --reader` for Gecko and `--webkit --reader` for WebKit.

For Chromium and Gecko the reader also checks **Saving…** while a second SQLite connection holds the writer lock. It rejects a write, edits the retained draft and retries. The two windows must see exactly one successful edit. A live page changes its title and color during the wait. In a separate check, a peer renames a tab while the editor is open.

The `--login` checks type made-up values into a [local practice page](../scripts/typing_test.py). CSS changes the background as each field receives the expected value. Both Windows and Linux check that input pauses on reload. Linux also switches focus between two windows and changes the address from the second window. The tests never open a password manager.

The `--linked` checks use [a local page](../crates/host/tests/web/compare.html) with the same button in different positions and lists of different lengths. They compare how far each list has scrolled after going down and back up. They also check that a mismatched button leaves the panes linked and that typing reaches only one pane in independent mode.

The [engine tests](../crates/host/tests/web/comparison.rs) cover cookies, storage, typing, private fields and recovery without a window. The [consent tests](../crates/host/tests/web/consent.rs) dismiss dialogs built like those of common consent platforms with one click. The [safety tests](../crates/host/tests/web/linked_safety.rs) open pages that try to send input to the wrong place. They forge what the page reports, swap or cover frames, replace the page just before a click and repeat the same button in every row. Run all three with one command:

```sh
scripts/desktop-lab.sh cargo test --locked -p mellow-host --features windows-ladybird --test web -- --ignored --test-threads 4 comparison:: consent:: linked_safety::
```

What another pane may get in each mode is decided in [gate.rs](../crates/compare/src/gate.rs). The rules for matching a control, cookie choices and private fields are in [target.js](../crates/compare/src/target.js), and the words and consent platforms that they know in [words.json](../crates/compare/src/words.json). Ladybird can’t run that script where the page’s own scripts can’t reach it, so [its helper](../crates/ladybird-browser/src/native.rs) follows the same rules in Rust. Both are tested against one [record of described controls](../crates/compare/tests/data/described.json). After a change to the rules, write the record again with `UPDATE=1 node --test scripts/tests/comparison-record.test.js` and read the difference.

To try a page by hand on a machine without a display, use the [windowless driver](../crates/desktop/examples/linked_lab.rs). It reads commands from a file, prints what each pane shows and saves frames. Set the same helper variables as for the engine tests, such as `MELLOW_CEF_OSR` and `MELLOW_GECKO`:

```sh
touch steps.txt
cargo run -p mellow-desktop --example linked_lab -- https://example.com/ steps.txt frames
```

Don’t sign in or submit forms on sites you don’t control.

The camera and microphone tests require `bwrap` from bubblewrap. The `--capture` run uses Chromium. Use `--mixed --capture` to run the same check in Gecko. Both runs and the [engine tests](../crates/host/tests/web/permissions.rs) use a simulated camera and microphone in an isolated device namespace. The two-window tests suspend each helper to check the shutdown deadline.

The `--dialogs` runs answer a website’s alert, confirmation and text prompt in each engine. They open Finder, switch tabs and close the tab on a second device while a dialog is on screen. The [engine tests](../crates/host/tests/web/dialogs.rs) check which page can receive a reply, including a late reply after navigation.

The `--downloads` runs create private home directories and exercise confirmation, cancellation, collision handling and direct attachments. The [engine tests](../crates/host/tests/web/downloads.rs) check redirects with cookies, stream interruption and consent that stays with the offering tab. The desktop app publishes the file only after [Windows Attachment Services](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-iattachmentexecute-save) or macOS quarantine processing succeeds. Linux records the web origin on filesystems that support extended attributes.

The [browser smoke test](../scripts/browser-smoke.py) starts two real windows, a relay and local web pages. It measures page requests, reads the displayed colors and enters text through the compositor. With `--mixed` it also switches engines and forces one replacement helper to fail. The additional runs exercise both engines’ developer tools, incoming links and cookie separation, a synthetic Zen import, keyboard navigation through 10,000 tabs and locked cross-device replay. The `--isolated` test has a peer close an isolated tab while the first device is in another Space, then checks that the draft is still editable. It also moves an address in both directions, then directly from an unlocked protected Space into a passwordless isolated Space. The [transfer tests](../crates/session/src/protected/transfer/tests.rs) interrupt the move before and after the destination write, run retries in parallel and replay an offline round trip. The `--storage` test verifies that each engine shares sign-ins across ordinary Spaces and keeps a separate session for each isolated Space. It checks that restarting the browser clears those sign-ins by default. With `--persistent`, the test opts in for both ordinary and isolated Spaces. After a restart it checks for unsolicited page loads, then clears ordinary site data while the isolated Space stays signed in. The [storage tests](../crates/host/tests/web/partitions.rs) also check IndexedDB, local storage, the Cache API, service workers, tab-specific session storage and uBlock Origin rules. The `--stall` test uses Linux process handles to suspend a single helper. The protected Space test plays a muted video from a local canvas, suspends its helper, then locks the Space. Set `MELLOW_BIN` to an extracted package directory and `MELLOW_CEF_OSR` to its `cef/mellowcef` executable to run the Python checks directly against the package. Unset `MELLOW_GECKO` so the shell resolves its sibling Gecko build. The optional `browser_native_tools` test opens a native Chromium DevTools window. Run it on a separate test desktop with `MELLOW_CHROMIUM_TOOLS=window MELLOW_TEST_NATIVE_INSPECTOR=1`. The [trace test](../scripts/wayland-timing.py) uses the separate instrumented lab view.

The `--device-sites` tests use a private Secret Service keyring and a new desktop profile. They check a sign-in across ordinary Spaces, lock a passwordless isolated Space, restart the browser, turn off saving for just that Space and choose to save site data when creating a protected Space. After unlocking the protected Space, they suspend its only running engine, confirm **Restart page** and check that the saved sign-in returns with exactly one page request. They then repeat the test with two live tabs. The restarted tab should use a temporary session. After the other tab responds, a new tab should use the saved sign-in.

To check scheduled clearing on Linux, set `MELLOW_TEST_CLOCK` to the absolute path of your installed `libfaketime.so.1` and run the `--persistent` test above. Repeat with `--mixed`. The test advances the desktop process clock by two days on one restart. The browser helpers, the relay and the host keep their normal clocks. Do not change the system clock.

### Check closed Gecko tabs

On Linux, set `MELLOW_GECKO` to the packaged `gecko/firefox`. Run `cargo test --locked -p mellow-host --test startup -- --ignored --exact retention::gecko_releases_closed_windows --nocapture` on its own so the test sees only one Gecko parent. Run it again with `MELLOW_GECKO_WAYLAND=0` to test headless rendering. Set `MELLOW_TEST_BURSTS=5` for five rounds on one profile.

Each round opens and closes 100 local pages in sequence. The test samples the Gecko parent through `/proc` and allows up to a minute for ordinary cleanup. After cleanup, the parent can use up to 256 MiB more resident memory and 32 more file descriptors than it used after the first page. The same parent must still open another page. The limits allow for caches and allocator overhead. They do not measure peak memory or child processes.

### Check startup DNS

Run `python3 scripts/test-startup-dns.py /path/to/Mellow-Next` on Linux with the unpacked browser package. Use an unprivileged user account with Python 3.12 or later, user namespaces, bubblewrap, iproute2 and `getent`.

The script creates a network namespace with only a loopback interface. Its DNS server records hostnames and answers every lookup with NXDOMAIN. It checks a control name, runs Chromium and Gecko against the local test page, and verifies renderer restrictions. The check fails if Firefox looks up hosts for sponsored tiles, automatic country detection or the add-on catalog. The output also lists lookups for other domains. This covers startup in a temporary profile. It cannot show the contents of an HTTPS request or check which connections a site makes later.

### Check renderer restrictions

Use `--check-renderers` in place of `--check-engines` for a stricter check. It requires Chromium, Gecko and any enabled optional engines to pass the engine checks and meet the following conditions on the first local page.

- On Linux, every matching process in the helper’s process tree must have [`NoNewPrivs`, no effective capabilities and a seccomp filter](https://man7.org/linux/man-pages/man5/proc_pid_status.5.html). The filter count must exceed Mellow’s. Chromium can report the same process ID in several PID namespaces. Mellow checks the innermost matching processes in those namespaces. For WebKitGTK it checks every web process from the helper.
- On Windows, Mellow verifies [job membership](https://learn.microsoft.com/en-us/windows/win32/api/jobapi/nf-jobapi-isprocessinjob) before reading the renderer’s [access token](https://learn.microsoft.com/en-us/windows/win32/api/securitybaseapi/nf-securitybaseapi-gettokeninformation). The integrity level must be at most `0x1000`. The token must be restricted or belong to an AppContainer.
- On macOS, the check identifies the renderer by its parent process, launch time and path inside the expected app bundle. It makes the [same sandbox query as Chromium](https://chromium.googlesource.com/chromium/src/+/main/sandbox/mac/seatbelt.cc) for that renderer and its helper. A sandbox on the helper could be inherited by the renderer, so the check requires a sandbox on the renderer and none on the helper. If the system query is unavailable, the check fails. It cannot tell which operations the sandbox allows.

Missing evidence and unsupported platforms fail the stricter check. Keep native sandbox tests in the release checklist. The report omits process IDs.

### Run on Hyprland

Use the extracted Linux browser. Install Hyprland 0.57, `hyprctl`, `kwin_wayland`, D-Bus, `grim`, `wtype` and bubblewrap. Choose a DRM render node you can access. The example uses the Radeon 610M on the test host. The test starts its own Hyprland session on a virtual KWin output. Neither compositor has access to your desktop session or physical input devices.

```sh
export MELLOW_BIN=/absolute/path/to/Mellow-Next
export MELLOW_TEST_RENDER_NODE=/dev/dri/renderD129
scripts/hyprland-test.sh --mixed
scripts/hyprland-test.sh --linked
scripts/hyprland-test.sh --registration
scripts/hyprland-test.sh --sidebar-timing
scripts/hyprland-test.sh --session-lock
scripts/hyprland-test.sh --session-lock --mixed
scripts/hyprland-test.sh --timing target/hyprland.jsonl --clients 5 --pairs 20
scripts/hyprland-test.sh --timing target/delay.jsonl --traffic --clients 5 --rtt-ms 150 --mix 1000
scripts/hyprland-test.sh --timing target/loss.jsonl --netem --traffic --clients 5 --mix 1000
scripts/hyprland-test.sh --timing target/shared.jsonl --shared-10mbit --direct-tls --traffic --clients 5 --resume 40
scripts/hyprland-test.sh --timing target/queued.jsonl --shared-10mbit --direct-tls --traffic --clients 5 --upload 40
```

Two windows send ten edits per round. The pair changes each round. `--rtt-ms 150` adds 50–75 ms per direction on the connection to the relay. For the packet loss test, put `--netem` immediately after the trace filename. The [network setup](../scripts/with-netem.sh) uses `unshare`, `setpriv`, `ip` and `tc` with the kernel’s netem queue. It adds 45 ms of delay with 5 ms of jitter and 0.4% random packet loss on the private loopback interface. This also affects requests to the local test site. Check the final netem queue statistics on standard error.

Use `--shared-10mbit` immediately after the trace filename to test a shared 10 Mbit/s connection. All clients and the relay share one 10 Mbit/s limit on loopback. The limit covers both directions together. This test adds 45 ms of delay per direction without random packet loss. Use separate runs for `--netem` and `--shared-10mbit`. Both apply only inside a temporary network namespace.

The `--session-lock` checks need `dbus-daemon` and Python with PyGObject. A [test login manager](../scripts/session_lock_test.py) sends lock and sleep notifications on a private D-Bus socket. The test keeps the browser focused and checks that a protected page closes while an ordinary page stays open. It never locks the host or puts it to sleep.

The test repeats with a protected Space in the background while an ordinary **New tab** save waits for the database. The protected page process must exit on lock or loss of focus before the write can finish.

The [launcher](../scripts/hyprland-test.sh) runs the browsers and relay in a private network namespace. Give each timing run a new filename. If a browser trial fails, the launcher keeps the partial trace and tries to save a PNG of the private display beside it as `<trace>.failed.png`. For the [four-engine experiment](LADYBIRD.md#four-engines-in-one-window), set the same two variables and run `MELLOW_TEST_HYPRLAND=1 scripts/ladybird-window.sh`.

### Test Linux web links

Use the extracted Linux package with `MELLOW_BIN` set to its `Mellow-Next` folder. Run `python3 scripts/linux-links.py` for Sway, `python3 scripts/linux-links.py --x11` for X11 or `scripts/hyprland-test.sh --registration` for Hyprland. The [test](../scripts/linux-links.py) uses a private home folder, keyring and application menu. Install GIO and desktop-file-utils alongside the display tools.

The listing follows the [Desktop Entry format](https://specifications.freedesktop.org/desktop-entry/latest/exec-variables.html) in `$XDG_DATA_HOME/applications`. The [default data directory](https://specifications.freedesktop.org/basedir/latest/) is `~/.local/share`. Mellow asks [update-desktop-database](https://man.archlinux.org/man/update-desktop-database.1.en) to refresh that directory’s MIME cache. It leaves [mimeapps.list](https://specifications.freedesktop.org/mime-apps/latest/default.html) alone.

### Run on X11

The [Linux X11 test](../scripts/x11-smoke.py) creates a private Xvfb display, Openbox session and keyring. It needs Xvfb, xauth, xprop, xwininfo, xdotool, Openbox with its themes, D-Bus, GNOME Keyring and Pillow with XCB support. Use a Vulkan or EGL driver that works on Xvfb. We ran the tests with Mesa’s Lavapipe. `--typing` types in new and older tabs without clicking the page, with Gecko on the headless path as on Windows and macOS.

```sh
export MELLOW_BIN=/absolute/path/to/Mellow-Next
export MELLOW_GECKO="$MELLOW_BIN/gecko/firefox"
python3 scripts/x11-smoke.py --demo --scale 1.5
python3 scripts/x11-smoke.py --scale 2
python3 scripts/x11-smoke.py --linked --scale 1.5
python3 scripts/x11-smoke.py --typing
python3 scripts/x11-smoke.py --following
python3 scripts/x11-smoke.py --fullscreen Chromium --scale 1.5
python3 scripts/x11-smoke.py --fullscreen Gecko
python3 scripts/x11-smoke.py --device-sites Chromium --scale 1.25
python3 scripts/x11-smoke.py --device-sites Gecko --scale 1.5
```

The [Windows check](../scripts/windows-ui.py) uses the same full-screen test under Wine. Both tests play a muted video from a local page in a split. The Gecko test opens the Inspector first, checks the bottom corners during playback and uses F12 to return to the Inspector.

```sh
python3 scripts/windows-ui.py target/dist/Mellow-Next-Windows.zip --fullscreen Chromium --scale 1.5
python3 scripts/windows-ui.py target/dist/Mellow-Next-Windows.zip --fullscreen Gecko --scale 1.5
```

### Restart while the keyboard changes

On the same private Sway setup as the [graphics test](#chromium-graphics-on-linux), run `python3 scripts/wayland-keyboard.py --launches 24`. Each launch uses a new virtual keyboard to enter and leave full screen with **F11**. The second launch used to crash when Sway sent modifier state before a usable keymap arrived. The [Linux platform backend](../vendor/gpui_platform_linux) comes from GPUI 0.3.0 at revision `531fd5d`.

### Resize a floating window

Install Sway, `swaymsg`, `wtype` and a Vulkan driver that works on a headless output. The [resize test](../scripts/window-resize.py) sets [client-side decorations](https://man.archlinux.org/man/sway.5.en) so Mellow Next draws the window frame. It drags each side and corner, then checks the position and size after each gesture.

```sh
cargo build --locked -p mellow-wayland --example smoke-pointer
cargo build --locked --release -p mellow-desktop -p mellow-lab
python3 scripts/window-resize.py
```

### Time the browser sidebar

The [browser timing test](../scripts/browser-timing.py) starts two or five independent windows on a private Sway display. The test presses Enter to open a local article, then middle-clicks the tab in another window to close it. Each trace records the first capture in which every window shows the changed row and the **New tab** label. The test checks which engine requested the article and fails on duplicate loads.

Use `--mix 1000` for 10,000 mixed edits. The test creates a folder and a subfolder before timing starts. Each round opens and renames two tabs, drags both into the subfolder, reverses their order, splits them and closes both from a different window. The two windows that send edits rotate each round. Timing starts at Enter, the middle click or the release at the end of a drag. The test checks the label widths, indentation, row order and split icons in the sidebar. Before releasing a split drag, the test checks that the target page has painted and that the bottom half shows the drop preview. `preview_us` records how long it waited for the preview. The sync clock starts on release and ends when the sidebars show the new split. It excludes page rendering in the new panes.

```sh
cargo build --locked -p mellow-wayland --example smoke-pointer
cargo build --locked --release -p mellow-desktop -p mellow-lab
out=$(mktemp -d)
scripts/desktop-lab.sh python3 scripts/browser-timing.py --clients 5 --pairs 5000 --trace "$out/browser.jsonl"
scripts/desktop-lab.sh python3 scripts/browser-timing.py --clients 5 --mix 1000 --traffic --trace "$out/mixed.jsonl"
scripts/desktop-lab.sh python3 scripts/browser-timing.py --clients 2 --pairs 50 --engine Gecko --rtt-ms 150 --trace "$out/gecko.jsonl"
scripts/desktop-lab.sh python3 scripts/browser-timing.py --clients 5 --resume 100 --rtt-ms 150 --trace "$out/resume.jsonl"
scripts/hyprland-test.sh --timing "$out/wake.jsonl" --clients 5 --direct-tls --rtt-ms 150 --wake 100 --traffic
```

With `--traffic`, rebuild `mellow-lab` first. The disposable relay counts TCP payload bytes in each direction across all clients, starting after they connect. This includes WebSocket framing, heartbeat messages, reconnects and any setup for the workload, such as creating the two folders. It excludes article loads, IP and TCP headers and the initial handshakes. The default test uses loopback without TLS. `bytes_per_trial` is the average for one edit, resume or upload trial. `child_cpu_s` includes the virtual display, input tools and screen captures.

`--rtt-ms` sets the maximum simulated round trip from a client to the relay. The resume test takes one browser offline with Finder. A separate local client commits 199 edits in another Space and one visible edit. The test checks that only the offline browser is behind, then measures from Enter on **Resume sync** to the updated sidebar. Browser traces include input dispatch and screen capture time. A timeout stays in the trace and stops the run.

`--wake` also hides the sidebar and suspends the offline browser process for at least three seconds. From the moment the process continues, the test times the first visible sidebar capture and the first updated capture that stays current for 100 ms. Only a `local` first capture proves the old view was visible. A `caught_up` first capture can miss a brief local view. This simulates a suspended desktop process on one machine. It doesn’t exercise system sleep or a phone’s app lifecycle.

### Trace an edit through sync

To see where an edit spent its time, build `mellow-lab` and `mellow-desktop` with `mellow-wire/local-stages` on Linux. Use a separate target directory to keep the test code out of release packages. Run the sidebar test above first to build the pointer helper.

```sh
out=$(mktemp -d)
cargo build --locked --release --target-dir target/timing -p mellow-wire -p mellow-lab -p mellow-desktop --features mellow-wire/local-stages
MELLOW_BIN="$PWD/target/timing/release" scripts/desktop-lab.sh python3 scripts/browser-timing.py --clients 5 --mix 4 --stages --rtt-ms 150 --direct-tls --trace "$out/stages.jsonl"
```

Use `--stages` with `--pairs` or `--mix`. For Hyprland, replace `mellow-lab` and `mellow-desktop` in a disposable copy of the extracted package with these test binaries. Put `--netem` immediately after the trace path if you want to simulate packet loss.

All processes use the same monotonic clock. For each edit, `saved_us`, `relay_us` and `applied_us` measure time from the gesture to each database commit in microseconds. `applied_us` follows the windows from left to right. The sender has a local save and a null entry in `applied_us`. `last_apply_us` is the time from the gesture to the last receiver commit. `max_paint_delay_us` is the longest wait from a receiver commit to the first capture showing that edit on the same window. It includes capture time.

The [test driver](../scripts/browser_stages.py) matches commits with a tag unique to that edit in that run. The trace keeps the timings and leaves out tags, URLs and page titles. Missing, ambiguous or out-of-order events stop the run and leave a diagnostic in the trace. An ordinary build has no timing probes. Use it for the main latency test.

### Time a network switch

Run this on Linux with `ip`, `ss`, `nft` and unprivileged user and network namespaces available. Put `--handoff` immediately after the trace path. The test creates a private network namespace with only a loopback interface. It runs the browsers without network administration privileges.

```sh
out=$(mktemp -d)
scripts/hyprland-test.sh --timing "$out/handoff.jsonl" --handoff --clients 5 --direct-tls --engine Gecko --pairs 50 --traffic --rtt-ms 150
```

The test drops packets on the existing relay connections in both directions. It makes one edit, waits 330 ms and checks that only the sender shows the change. Timing begins when the test adds or removes an address on its private loopback interface. It ends when the last window shows the edit. The test leaves new connections alone and checks the packet counters after each trial. The trace measures recovery once a new route is available. The initial outage and time spent joining another network are outside that interval.

### Check a hidden sidebar

`--hidden 50` runs 50 open and close pairs. Before each edit the test hides the receiving sidebar with Ctrl+B. After one second it checks the other windows, confirms the receiver is still hidden and presses Ctrl+B again. The test stops if the first nonblank capture shows the old tab list or the list is unreadable. It records the wait before the shortcut separately from the time to the first nonblank capture. A screen capture can miss a frame. Use [a camera](HARDWARE.md#score-a-camera-recording) to check the first frame on a physical display.

```sh
out=$(mktemp -d)
scripts/hyprland-test.sh --timing "$out/hidden.jsonl" --clients 5 --direct-tls --rtt-ms 150 --hidden 50 --folder-tabs 10000
```

### Time an offline upload

Use `--upload` to time a writer that reconnects with queued edits. A separate writer saves 200 edits offline, including a final change in the visible Space. The test checks that every browser still shows the previous state. Timing starts when the test reconnects the writer and ends when the last window shows the change. The writer waits for the relay to confirm its entire queue before the next trial. Its confirmation time is separate from the time to display the change.

Use `--folder-tabs 10000` to populate a folder in the same Space before a run. The test checks the first rows, collapses the folder in every window and records that setup time separately. For mixed edits and open/close pairs, the writer goes offline before the first timed edit.

```sh
scripts/hyprland-test.sh --timing "$out/upload.jsonl" --clients 5 --upload 100 --traffic --rtt-ms 150
scripts/hyprland-test.sh --timing "$out/folder.jsonl" --clients 5 --folder-tabs 10000 --mix 100 --traffic
scripts/hyprland-test.sh --timing "$out/secure.jsonl" --netem --direct-tls --clients 2 --upload 200 --traffic
```

With `--direct-tls`, the lab creates a loopback relay with a fresh identity and pairs one device for each test profile. The clients pin that relay identity and authenticate with their own keys. With `--traffic`, the test counts TLS traffic after setup, including new handshakes on reconnect. Pairing uses disposable keys and runs before measurement. The test profiles start with no key changes or saved checkpoints.

The upload trace records `live_us` when the client reports a live connection, `confirmed_us` when its queue clears and `upload_us` at the last visible change. With `--traffic`, `accept_us` measures from reconnect to the relay accepting the TCP socket. That field stays empty if more than one socket connects. With `--rtt-ms`, a local proxy delays the byte stream after TCP connects. Use `--netem` to include delay and loss during TCP setup.

### Time sync while a page helper is suspended

On Linux, add `--stall-renderer 0` to a mixed run. After the second rename, the test suspends the helper that loaded both pages. It checks that the process is suspended, then drags both tabs into the subfolder, reverses their order, splits them and closes both from another window. It releases the helper at the end of the round, even if an edit times out. Use `--stall-renderer 12` to leave the helper stopped for 12 seconds before the first drag.

Trace records for the six edits during each pause include `suspended_helper_peer`. In the summary, `suspended` measures the slowest other sidebar for those six edits. `suspended_receiver` measures how long the window with the suspended helper took to show the four edits made in another window. Neither measure includes the wait before the first drag.

```sh
out=$(mktemp -d)
export MELLOW_BIN=/path/to/Mellow-Next
export MELLOW_TEST_RENDER_NODE=/dev/dri/renderD128
scripts/hyprland-test.sh --timing "$out/stopped.jsonl" --clients 5 --engine Gecko --mix 2 --stall-renderer 12 --rtt-ms 150 --traffic
```

### Time sync through a renderer restart

On Linux, use `--restart-renderer` with `--mix`. In each round the test kills one of its own page helpers as it drops a tab into a split. It reloads one pane, then another window closes the other tab. Use the same setup as for a suspended helper.

```sh
scripts/hyprland-test.sh --timing "$out/restart.jsonl" --clients 5 --engine Gecko --mix 30 --restart-renderer --direct-tls --rtt-ms 150 --traffic
```

`with_kill` includes the kill signal and the drop in one timing interval. The helper can exit before the browser handles the drop. `during_start` covers edits whose measurements overlap the new helper before the first page request. `without_overlap` counts samples left out of those groups. A separate `recovery` record times the crash panel from the kill signal. It also times the page request and the first matching capture from the reload shortcut. Each reload uses a distinct page color. Screen captures give upper bounds. An unidentified crash panel has no time.

### Time Windows under Wine with Linux

Use the [Windows and Linux timing test](../scripts/cross-timing.py) with the unpaired Windows desktop ZIP that contains `mellow-desktop.exe`. Install Wine, python-xlib and the [X11 test dependencies](#run-on-x11). The commands use the Linux release binaries from the sidebar test above. To test an extracted Linux package, set `MELLOW_BIN` to its directory and omit `scripts/desktop-lab.sh`.

```sh
out=$(mktemp -d)
win=target/dist/Mellow-Next-Windows.zip
scripts/desktop-lab.sh python3 scripts/cross-timing.py "$win" --clients 5 --direct-tls --check-replies --rtt-ms 150 --trace "$out/replies.jsonl"
scripts/desktop-lab.sh python3 scripts/cross-timing.py "$win" --pairs 100 --trace "$out/local.jsonl"
scripts/desktop-lab.sh python3 scripts/cross-timing.py "$win" --clients 5 --engine Gecko --pairs 100 --rtt-ms 150 --trace "$out/delay.jsonl"
scripts/desktop-lab.sh python3 scripts/cross-timing.py "$win" --clients 5 --resume 50 --rtt-ms 150 --trace "$out/resume.jsonl"
scripts/desktop-lab.sh python3 scripts/cross-timing.py "$win" --clients 5 --direct-tls --upload 100 --rtt-ms 150 --trace "$out/wine-upload.jsonl"
scripts/desktop-lab.sh python3 scripts/cross-timing.py "$win" --clients 5 --direct-tls --engine Gecko --hidden 50 --rtt-ms 150 --trace "$out/wine-hidden.jsonl"
```

Use `--check-replies` to test [the two-minute check](PERSONAL-SYNC.md#check-when-other-devices-draw-an-edit). Install Tesseract with English data. Each window adds one folder. The test reads the revision, reply count and **Slowest** from the sender’s **Check sync timing** view. It fails if any reply is missing. This trace measures the time from the start of the local save until the last reply, in milliseconds. Use the other tests for the delay before an edit becomes visible.

The first window runs the Windows build in a new Wine prefix. One or four Linux windows join the same temporary relay. Each tab opens on one platform and closes on the other. The test samples all visible sidebars in one X11 capture, checks the engine and counts requests to the local page. The summary groups edits by sender and catch-up times by returning platform. For an offline upload, it reports the slowest visible sidebar on each platform. Each trace uses window 1 for Windows. These runs don’t measure native Windows graphics or a physical network.

### Run the five-client handoff on Linux

Use the Windows ZIP and X11 setup above. Build the [Swift](../scripts/test-swift.sh) and Kotlin test clients from the same checkout. Each handoff starts a temporary relay, two Linux browser windows, one Windows browser under Wine and two clients using the mobile bindings.

```sh
scripts/test-swift.sh
android/gradlew -p android :app:prepareHandoff
scripts/desktop-lab.sh python3 scripts/cross-timing.py "$win" --handoff --clients 5 --direct-tls --rtt-ms 150 --trace "$out/handoff.jsonl"
scripts/desktop-lab.sh python3 scripts/cross-timing.py "$win" --handoff-rotated --direct-tls --rtt-ms 150 --trace "$out/rotated.jsonl"
```

Install Tesseract with English data for both runs. Before selecting a tab that just arrived from another client, the test reads its name in each desktop sidebar and checks that the chosen window has keyboard focus. In the `--handoff` run, the window without Gecko must show that it is running Chromium and that the requested engine is Gecko. Use `--handoff-rotated` for one online round in which Swift opens the tab, Windows moves it, one Linux window renames it and the other closes it. Kotlin checks the tab after each step.

Use Windows and Linux builds with Gecko and Chromium. The [test](../scripts/handoff_test.py) withholds Gecko from the second Linux window for the fallback check. It compares all five journals, checks which client made each edit and follows a pending Swift rename through reconnect. Use the [hardware run](HARDWARE.md#first-run-on-real-devices) to check native controls and visible timing.

Both `--handoff` and `--handoff-rotated` compare visit IDs across all five clients, including repeat visits. In `--handoff`, Swift then goes offline a second time. The Windows app under Wine uses **Clear history**. The first Linux window reloads the same page in Gecko. When Swift reconnects, all five clients must have only the new visit and the original 17 edits.

### Check history during a large sync

Run these history checks on Linux with a temporary directory on disk. The [first](../crates/sync/src/replica/visits/load.rs) measures searches across 100,000 encrypted visits while another thread renames tabs. The [second](../crates/sync/tests/devices/large_history.rs) syncs another 100,000 visits to three more clients over direct TLS while all four take turns renaming a tab. It then checks what an offline client and a newly linked client see after **Clear history**.

```sh
(
    mkdir -p target/history-checks
    export TMPDIR="$PWD/target/history-checks"
    cargo test --locked --release -p mellow-sync --lib replica::visits::load::long_history_search -- --ignored --exact --nocapture
    cargo test --locked --release -p mellow-sync --features restore --test devices large_history::sidebar_edits_during_history_replay -- --ignored --exact --nocapture
)
```

### Time the original sync lab

Use new trace paths for each run. These commands create disposable directories for their databases. The JSONL files contain one record per edit or resume trial. `network` adds jitter and delay to the WebSocket byte streams on loopback. `burst` starts all writers together against one folder. `faults` uses a seeded delivery schedule.

```sh
out=$(mktemp -d)
lab=target/release/mellow-lab
"$lab" bench 2 10000 "$out/model-2.jsonl"
"$lab" bench 5 10000 "$out/model-5.jsonl"
"$lab" network 5 1000 150 "$out/delayed.jsonl"
"$lab" resume 5 20 "$out/resume.jsonl"
"$lab" burst 5 5000 "$out/burst.jsonl"
"$lab" faults 20261226 10000
```

For the display test, install Python 3.10+, Sway, swaymsg, grim, wtype and a Vulkan driver that works on a headless output. Build the release desktop and lab first. Each invocation starts a private Sway compositor, a relay and independent GPUI processes. The argument after the window count is the number of open and close **pairs**. The following loop records 10,000 actions per window count.

```sh
for count in 2 5; do
    for part in 1 2 3 4; do
        python3 scripts/wayland-timing.py "$count" 1250 "$out/pixels-$count-$part.jsonl"
    done
done
```

Combine only runs of the same workload. Give the trace checker the number of peers, the expected total sample count and the files. It checks the sequence and recomputes the slowest peer time for each edit. A missing sample, a recorded timeout or a mismatched time fails the check.

```sh
python3 scripts/trace-summary.py 5 10000 "$out"/pixels-5-*.jsonl
python3 scripts/trace-summary.py 5 10000 "$out/model-5.jsonl"
```

The display test uses the default font size and scale. It checks matching edit markers and row pixels in the same captured frame. It fails on timeouts. Review the [measurement limits](RESULTS.md) before comparing the display results with a physical-device run.

### Packet loss and clock skew on Linux

The [network test wrapper](../scripts/with-netem.sh) creates an unprivileged user namespace and a network namespace, checks that only loopback exists, then adds a 45 ms delay with 5 ms jitter and 0.4% random packet loss. It prints the netem queue statistics when the command exits. Use Linux with user namespaces, util-linux `unshare` with `--map-current-user` and `--keep-caps`, iproute2 with netem support and the release binaries. The host network stays unchanged. Run the wrapper as a regular user.

```sh
scripts/with-netem.sh "$lab" bench 5 1000 "$out/loss-model.jsonl"
scripts/with-netem.sh python3 scripts/wayland-timing.py 5 200 "$out/loss-screen.jsonl"
```

Repeat the display check with `--clock-skew /usr/lib/faketime/libfaketime.so.1` after the trace path. Give this run a new trace path and use the actual path to your installed libfaketime library. The harness verifies a seven-day clock offset in each client environment, alternating ahead of and behind the relay. The relay and test harness keep the host clock. Recorded times use the host monotonic clock in every process.

Run `python3 -B -m unittest discover -s scripts/tests` to check that the trace reader rejects missing, corrupt and duplicate observations.
