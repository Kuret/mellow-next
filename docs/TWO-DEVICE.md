# Test sync on Windows and Android

You need a Windows x64 PC and an ARM64 Android phone. You can manage the Linux host entirely over SSH. It serves the downloads and runs the relay. Use synthetic data only. Both apps save their test keys in local files.

## Join a running test

1. Connect both devices to Tailscale with the same account as the host. Open the private HTTPS link on each device and download its app. Run the unsigned EXE on Windows. Install the debug APK on Android.
2. Open Mellow Next on each device and choose **Join test**. Wait until both apps show **Live**. The first PC and the first phone to join keep their slots for the rest of the test.

Open a tab on the phone. Check that the PC shows the same edit ID. Rename the tab on the PC, then close it on the phone. The tab should disappear on the PC. Choose **Go offline** on the phone, add a different tab on each device and choose **Reconnect** on the phone. Both tabs should survive on both devices, even after restarting the apps.

The private page shows connections and the latest edit the relay committed. Check the apps themselves for the matching edit. To [measure latency](HARDWARE.md), film both screens together.

The standalone EXE runs the sidebar and sync test. To try Chromium, close that app, extract the optional ZIP and run `Mellow-Next.exe` next to its `cef` folder. Both downloads use the same test profile under `%USERPROFILE%\.mellow-next-lab\trials`. Each Android test build uses its own application ID.

If joining fails, check the private page on that device and retry from the same installation. Keep the local data if joining was interrupted. Clearing app data, reinstalling or switching devices can leave a slot tied to the previous installation. Use a fresh test in that case.

## Prepare a new test over SSH

Skip this section if you already have a link. Use a private, untagged Tailscale host with HTTPS enabled. Install `jq` and pick an unused port. Check `tailscale serve status` before using port 9443. Run these commands from the repository root on Linux. Use a new directory for each test.

```sh
set -e
umask 077
root="$PWD/.lab/windows-android"
mkdir -p "$PWD/.lab"
mkdir "$root" "$root/files"
name=$(tailscale status --json | jq -er '.Self.DNSName | rtrimstr(".") | select(length > 0)')
cargo build --locked --release -p mellow-lab
cp target/release/mellow-lab "$root/"
"$root/mellow-lab" init "$root/peers" "wss://${name}:9443/v1/live" 2
jq -er '.endpoint + "#" + .binding.stream.scope' "$root/peers/peer-1.mellow.json" > "$root/target"
```

Use the [build prerequisites](BUILD.md) for each platform. Set `MELLOW_TRIAL` for both builds to the contents of the `target` file in the private directory. That file contains the endpoint and test ID. Keep the entire `peers` directory on the host. It contains credentials, the encryption key and the relay database.

Build the phone app on Linux with JDK 21.

```sh
MELLOW_TRIAL="$(cat "$root/target")" android/gradlew -p android \
  --project-cache-dir "$PWD/android/.gradle/trial" :app:assembleDebug
cp android/app/build/pair/outputs/apk/debug/app-debug.apk "$root/files/Mellow-Next.apk"
```

On Windows, copy the `target` file from the host’s private directory to `trial.txt` in the parent directory of the repository. In a developer PowerShell at the repository root, set `MELLOW_TRIAL` from that file and build both downloads.

```powershell
$env:MELLOW_TRIAL = (Get-Content ..\trial.txt -Raw).Trim()
cargo build --locked --release -p mellow-desktop
Remove-Item Env:MELLOW_TRIAL
Copy-Item target\release\mellow-desktop.exe target\Mellow-Next.exe
.\scripts\desktop-lab.ps1 python scripts\windows-zip.py --trial target\release target\cef\bundle target\cef\sdk target\Mellow-Next-Windows.zip
```

Copy `Mellow-Next.exe` and `Mellow-Next-Windows.zip` from the Windows `target` directory to `"$root/files"` on Linux. Confirm that `files` contains the EXE, APK and ZIP, then start the host.

```sh
(cd "$root/files" && sha256sum Mellow-Next.exe Mellow-Next.apk Mellow-Next-Windows.zip > SHA256SUMS)
setsid nohup "$PWD/scripts/serve-trial.sh" "$root" 9443 >"$root/server.log" 2>&1 < /dev/null &
```

Find the HTTPS link in `server.log`. The host checks the Tailscale account on every request. It also checks the Tailscale device and OS when an app joins or connects. The Unix socket relies on [Tailscale Serve](https://tailscale.com/docs/features/tailscale-serve) for identity headers. Keep the socket in the private directory.

To stop the test from the repository root, run the following command. This removes the temporary HTTPS mapping and keeps the profiles and database. To resume, set `root` to the same directory and repeat only the `setsid` command.

```sh
kill -- -"$(cat .lab/windows-android/server.pid)"
```
