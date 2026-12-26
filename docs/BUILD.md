# Build the lab

Run commands from the repository root. Rustup reads the toolchain pin. Keep Cargo’s default `target` directory. The scripts use it for generated bindings, native libraries and downloaded browser components. The main workspace and the optional CEF helper have separate lockfiles.

## Core and relay

Use a C/C++ toolchain, CMake and Rustup. Only the desktop and engine tests need a display stack.

```sh
cargo test --locked -p mellow-model -p mellow-relay -p mellow-sync -p mellow-lab -p mellow-session
cargo build --locked --release -p mellow-lab -p mellow-relay
```

The model owns stable IDs, command ordering rules, folder recovery and split trees. The relay orders encrypted envelopes per stream and commits them to SQLite before publishing. The sync client applies edits in sequence, replays its durable local queue and keeps receipt and application positions separate while locked. The session crate exposes that same state to GPUI and to the generated Kotlin and Swift bindings.

## Desktop

**Linux x64** · Install a C/C++ compiler, Clang, CMake, pkg-config, fontconfig, FreeType, X11/XCB, Wayland, libxkbcommon and Pixman development files. The app needs fonts and a Vulkan driver. For real engines, install GTK 3, NSS, the usual Firefox and Chromium runtime libraries, Python 3, curl, binutils, tar, gzip, xz and bzip2. Use a regular user with working browser sandboxes. Keep the engine archive in a writable location that supports hard links.

```sh
cargo build --locked --release -p mellow-desktop -p mellow-lab -p mellow-relay
target/release/mellow-lab demo 2
scripts/desktop-lab.sh target/release/mellow-lab demo 2
scripts/linux-package.sh
```

Close the first demo before starting the second. The last two commands fetch real, pinned engines on first use. The [Linux download script](../scripts/linux-engines.sh) verifies Firefox, CEF client and signed uBO archives. The CEF helper also uses its own SDK under `target/cef`. The package goes to `target/dist`. Always extract it into a fresh directory.

**Windows x64** · Use the MSVC Rust toolchain, Visual Studio C++ tools, a Windows SDK with the DirectX shader compiler, CMake and Python. In a developer PowerShell, build the release executables, then run with the bundled CEF sandbox bootstrap.

```powershell
cargo build --locked --release -p mellow-desktop -p mellow-lab -p mellow-relay
.\scripts\desktop-lab.ps1 .\target\release\mellow-lab.exe demo 2
```

The CEF helper is a DLL loaded by the matching bootstrap. Keep the manifest, libraries and locales together. The [ZIP packager](../scripts/windows-zip.py) checks for the expected sandbox ABI. A headless cross-build of GPUI needs compiled shaders. Verify the executable contains real shader objects before trying the UI.

**macOS** · Use Xcode and its command line tools, CMake and Rustup. Start with macOS 14 or newer. Run `scripts/desktop-lab.sh scripts/macos-app.sh` to include CEF or `scripts/macos-app.sh` to test just the sidebar. The script prints the app path and verifies the local ad hoc signatures. For a two-window trial, run `scripts/desktop-lab.sh target/release/mellow-lab demo 2`. Native signing, sandbox and window behavior still need verification.

## Mobile

**Android** · On Linux or macOS use JDK 21, the Android SDK platform 37.2, build tools and NDK 29.0.14206865. Set `ANDROID_HOME` to the SDK root. Gradle generates Kotlin bindings and builds both Rust libraries before packaging.

```sh
rustup target add aarch64-linux-android x86_64-linux-android
android/gradlew -p android :app:assembleDebug :app:testDebugUnitTest :app:lintDebug
```

The debug APK is `android/app/build/outputs/apk/debug/app-debug.apk`. It uses `app.mellownext.lab` and supports ARM64 and x86-64 on Android 8 or later. Some engine checks require a current System WebView.

**iOS and iPadOS** · Use Xcode on a Mac. Run `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`. For an Intel simulator add `x86_64-apple-ios`. Open `ios/MellowNext.xcodeproj`, select the MellowNext scheme, pick one device or simulator architecture and build for iOS 17 or later. For a physical device choose your signing team and a unique bundle identifier. The first build generates Swift bindings, a module map and the Rust static library.

**Check both bindings on one host** · With Swift, JDK 21 and the Android prerequisites available, run `scripts/test-interop.sh`. It compiles and runs the Swift smoke test, then uses two Kotlin sessions and a Swift peer against one real relay. This exercises the language bindings separately from the native views.

## Reproduce the checks

On a Linux host with desktop dependencies installed, run the standard tests, followed by the three opt-in tests that launch browser processes.

```sh
cargo fmt --all --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
scripts/desktop-lab.sh cargo test --locked -p mellow-host --test engines -- --ignored --nocapture
```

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
