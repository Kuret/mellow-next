# Mellow Next

Open a tab in one window and watch it appear in another. Disconnect one window, edit both sides, then reconnect. The first milestone tests how quickly the slowest screen updates and whether every device keeps the same tabs, folders and splits.

**Use synthetic data only.** This is a private test build. It opens controlled pages on the device. It has its own profiles, encrypted edit log and relay. It never needs a Mellow, Firefox or Zen profile. Test keys are stored in plain text in the profile files. The lock button tests what disappears from the screen. Anyone who can read the profile can unlock it.

[Results](docs/RESULTS.md) · [Test Windows and Android over Tailscale](docs/TWO-DEVICE.md) · [Test on five devices](docs/HARDWARE.md) · [Build and reproduce the tests](docs/BUILD.md)

## Two windows on one computer

- **Linux x64** · Extract the archive into a writable directory on a filesystem that supports hard links. From the extracted `Mellow-Next` directory, run `./Mellow-Next demo 2`. Use a Wayland session with Vulkan, Python 3 and the usual Firefox and Chromium runtime libraries.
- **Windows x64** · Extract the entire ZIP into a new folder. Open `Demo.cmd`. Keep the `cef` folder beside the executables. This package still needs a native Windows test.
- **From source** · With Rustup and the [desktop dependencies](docs/BUILD.md) installed, run the following from the project root. This gives you the sidebar without downloading browser engines.

```sh
cargo build --locked --release -p mellow-desktop -p mellow-lab -p mellow-relay
target/release/mellow-lab demo 2
```

Use `demo 5` for five windows. The demo starts a private relay and creates a different profile for each window. Closing all windows deletes the demo profiles. To keep test data, start the desktop app without the `demo` command, or follow the [device setup](docs/HARDWARE.md).

1. Choose **New tab** in the first window. Find the same short edit ID in both windows. Rename the tab in the second window. The first window keeps its selection.
2. Add a folder above a tab. Select the tab and choose **Into folder above**. Add another tab, choose **Split with another tab**, then **Swap panes**.
3. Choose **Go offline** in the second window. Rename a tab there and move it in the first. Choose **Reconnect**. Both changes should survive. If one device closes a tab, a stale move must never bring it back.
4. Lock the second window and close a tab in the first. Unlock the second. Its sidebar should catch up without showing the previous page.

On desktop, Ctrl+T opens a tab, Ctrl+W closes it, F2 renames it and Alt+↑ or Alt+↓ moves it. Use Command instead of Ctrl on macOS.

## Try two engines

In the Linux package, **Compare engines** opens Chromium and Gecko side by side. These pages are local experiments. To try the shared layout, set one tab to Gecko and another to Chromium, split them and choose **Load split**. Each tab inherits the Space preference, then the global preference, unless you give it an override. If a device falls back to another engine, it keeps the requested engine in sync.

Click the counters and type different words in the two panes. Freeze one, type in the other and make a change in another window. Both the live pane and the sidebar should respond. Test a remote close with text in a loaded tab. On desktop, **Reopen as new tab** opens the local copy with a new tab ID. Copy any text you need before locking or ending the test.

The [results](docs/RESULTS.md) distinguish the real Firefox add-on, the built-in test filters and the platforms that still need a device run. The lab has one shared test Space. Engine isolation experiments use separate local storage. Production password protection, ordinary browsing, Essentials and import from Zen are outside this milestone.
