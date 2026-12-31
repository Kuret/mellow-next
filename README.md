# Mellow Next

Open a page on one device. The tab appears in the other sidebars without taking focus or making a request to the site. Select it to load it locally. On a device with two engines, try the same address in Chromium and Gecko side by side.

**Private browser preview. Use test pages and synthetic data.** The desktop and mobile apps can reach the web. Keep personal browsing, real credentials and existing profiles out of this build. The browser uses the [device key store](docs/BROWSER.md#saved-device-credentials). Disposable lab profiles and the test host still hold ordinary sync credentials in plain text. **Hide session** only covers the screen. [Protected Spaces](docs/BROWSER.md#test-a-protected-space) have their own passwords and separate encrypted data.

[Preview notes](docs/PREVIEW.md) · [Try Windows and Android](docs/TWO-DEVICE.md) · [Try Mac, iPhone or iPad](docs/APPLE.md) · [Run your own relay](docs/PERSONAL-SYNC.md) · [Browser guide](docs/BROWSER.md) · [Build from source](docs/BUILD.md) · [Choose CI checks](docs/BUILD.md#choose-the-checks-to-run) · [Test all five platforms](docs/HARDWARE.md) · [Test results](docs/RESULTS.md)

## Try personal sync

Install the [personal relay](docs/PERSONAL-SYNC.md) on x64 or ARM64 Linux. Use [direct TLS](docs/PERSONAL-SYNC.md#direct-tls) on your LAN or a [VPS with restricted access](docs/PERSONAL-SYNC.md#direct-tls-on-a-vps). The [Docker image](docs/PERSONAL-SYNC.md#docker) also uses direct TLS. [Tailscale](docs/PERSONAL-SYNC.md#tailscale) is optional. In a regular browser build, choose **Sync → Link this device**. After setup, use **Add a device** to approve each new device. Keep a one-time recovery code somewhere you can reach if you lose every device.

Use [Search history](docs/BROWSER.md#search-your-history) to find a page you visited on another device. Only visits in ordinary Spaces sync.

In the personal Windows x64 build, press **Ctrl+E** to change the current tab’s engine. Alongside Chromium and Gecko, the menu offers [Ladybird](docs/LADYBIRD.md#ladybird-on-windows) and [Chromium + uBO](docs/CHROMIUM-UBO.md#windows-x64) when the build includes them. Use **Compare with linked input** to try the same page in several engines.

## Start a disposable two-window test

- **Linux x64** · Extract the browser archive on a writable filesystem that supports hard links. In the extracted `Mellow-Next` folder, run `./Mellow-Next demo 2` under Wayland or X11 with a Vulkan or EGL driver, Python 3 and the usual Firefox and Chromium runtime libraries.
- **Windows x64** · Extract the full desktop ZIP into a new folder. Open `Demo.cmd`. The private two-device package has a different launcher. Follow its [join instructions](docs/TWO-DEVICE.md).
- **Linux source tree** · With the [build tools](docs/BUILD.md) installed, run the commands below. The first run downloads the engine components and Mozilla source. Skip the Python command for a Chromium-only test.

```sh
cargo build --locked --release -p mellow-desktop -p mellow-lab -p mellow-relay
python3 helpers/gecko/build.py linux
scripts/desktop-lab.sh target/release/mellow-lab demo 2
```

Use `demo 5` for five windows. The demo starts a local relay with separate profiles and deletes them when the windows close. Launch the desktop app without `demo` to keep a local test profile. Run `mellow-desktop --lab` for the older synthetic sync and engine controls.

## Try the browser

1. Press **Ctrl+T**, enter a test address and press **Enter**. In the second window, select the new tab. Rename it with **F2**. The first window should keep its selection.
2. In the first window, press **Ctrl+E** and choose **Compare with Gecko** or **Compare with Chromium**. The original page stays open. Drag the divider and release it to save the proportions.
3. Type some disposable text in a form. Close the same tab from the other window. The shared tab should disappear while the edited page stays available locally. Copy any text you need before hiding the session or quitting.
4. Choose **Work offline** in the sidebar’s sync menu. Make a change on each side, then choose **Resume sync**. Confirm both changes arrived. Check the [measurement guide](docs/HARDWARE.md) before timing a run.
5. Try a [sample Zen import](docs/BROWSER.md#review-a-zen-snapshot) or create a protected Space with a disposable password. Check what the other device can see before you unlock the protected Space.

The browser uses its own data directory and relay. Existing Mellow and Zen profiles remain separate. Use matching builds on a new stream when testing new commands.

On Linux, the [Ladybird lab](docs/LADYBIRD.md#compare-your-own-static-site) can open your static site in up to four engines. Over SSH, save the comparison as a PNG.
