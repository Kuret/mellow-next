# Run your own sync relay

Use a fresh relay for one person. Your first browser creates the keys. Each device you approve gets its own credential. The relay stores encrypted edits and puts them in order. It can see when devices connect, the size and timing of updates, opaque IDs and which device approved another.

**Use disposable data in this preview.** Keep personal passwords, real browsing and existing profiles out of the test. Use the regular browser builds. The two-device test uses separate test profiles with keys on the host.

## Start the relay on Linux

You need an always-on x64 Linux host with Bash 5, jq, flock, GNU coreutils and a working Tailscale connection. Sign your devices into the same tailnet. Enable MagicDNS and HTTPS for [Tailscale Serve](https://tailscale.com/docs/features/tailscale-serve). Allow only your devices to reach the host on that port. Pick an unused port between 1024 and 65535. The default is 9445.

Extract `Mellow-Next-Relay-Linux-x64.tar.gz`. In the extracted directory, run the following commands as your normal user.

```sh
tailscale serve status
./mellow-sync init 9445
./mellow-sync serve
```

Run `init` only once. It creates a private directory at `$XDG_DATA_HOME/mellow-next/relay` or `~/.local/share/mellow-next/relay` and prints the path to `setup-code.txt`. To choose another directory, set `MELLOW_RELAY_HOME` to an absolute path for every command. Use an empty directory on local storage.

Keep `serve` running. Over SSH you can use a dedicated tmux session and detach it. Press Ctrl+C in that session to stop the relay. To restart it, run only `./mellow-sync serve`. The launcher checks the saved hostname and port, starts a private Unix socket, then maps it with [Tailscale Serve](https://tailscale.com/docs/reference/tailscale-cli/serve). It leaves other mappings in place. Keep the hostname and port stable after connecting the first device.

## Connect the first browser

1. Launch the regular app. On Windows, extract the whole ZIP and start `mellow-desktop.exe`. On Linux, run `./Mellow-Next` with your keyring unlocked. On Android, install the regular APK. Skip the demo launchers.
2. Open **Sync** in the sidebar of an ordinary Space. Choose **Link this device**. On desktop you can also press **Ctrl+L** and enter `> link this device`.
3. Read the setup file privately on the host or over SSH. Paste the entire code into the browser and choose **Review code**. Verify that the relay address matches the host and port. Choose **Start sync**.
4. Delete the setup file after linking. Clear any clipboard history that might contain the code. Keep codes out of shell arguments, screenshots, logs and chat.

The setup code expires after one hour. If it expires before the first device joins, run `./mellow-sync reissue`. This writes a new file and invalidates the previous code. Once a device joins, only a linked browser can add more devices.

Your local tabs stay in their own profile. Use **Switch to local tabs** or **Switch to synced tabs** in Sync. Finish downloads and save any drafts or recovered pages before switching. A browser with a test profile or an existing sync connection can’t link a second profile in the same data directory.

### Copy local tabs into sync

Linking a device leaves its existing tabs in the local profile. To copy an ordinary Space or Essentials, switch to synced tabs and open **Sync → Copy local tabs**. Choose one ordinary Space or **Essentials**. Check the names and full addresses, including any private information in the links. Choose **Copy to sync** to confirm.

The first copy creates a new Space. If the name is taken, look for `(local)` or `(local 2)` after it. New tiles go straight into your synced Essentials. Select a copied tab to load it. Once it’s on screen, it follows [address changes from other devices](BROWSER.md#when-two-devices-change-the-same-tab).

You can repeat the copy to add new tabs and folders. It leaves previously copied items alone, even if you renamed or closed them in sync. If you moved a copied folder to another Space or closed it, new items in that folder are skipped. A split comes across when all its tabs are new. A tab’s engine choice and a new Space’s engine setting are copied too.

The originals, history, sign-ins, drafts and local engine default stay on the device. Isolated and protected Spaces are excluded. You can copy while offline. Changes will sync when you reconnect.

## Add a phone or computer

1. On a linked device, choose **Sync → Add a device → Create link code**. Keep the screen private. The code lasts ten minutes.
2. On the new device, choose **Sync → Link this device**. Scan the QR code on a supported phone or paste the code. Check the relay address and choose **Request access**.
3. On the linked device, choose **Check for request**. Enter the eight digits shown on the new device. Approve only a request you just started.
4. Choose **Finish linking** on the new device. If interrupted, open **Sync** again and choose **Resume**. Open a test tab on one device. The other sidebar should show it without loading the page until you select it.

## Keep a recovery code

This step is optional. On a linked device, choose **Sync → Recovery code → Create recovery code**. Store the code somewhere you can reach if you lose every device. After **Done**, the browser won’t show it again. Anyone with the code and access to your relay can use it once. Remove an unused or exposed code in **Linked devices**.

On a fresh installation, choose **Link this device**, paste or scan the recovery code, verify the address and choose **Use recovery code**. Create a new code after recovery. You can recover synced tabs and passwordless isolated Spaces while the relay is intact. Protected Spaces still require their own passwords. Unsynced edits, cookies, local history and form drafts stay on the original device.

## Remove a lost device

Open **Sync → Linked devices** on another device. Match the platform and the first eight characters of its ID. Remove the lost device. This blocks its credential and changes the keys for future edits. Offline devices receive the change when they reconnect. Data already on the lost device can’t be erased remotely.

If you only have SSH access, run `./mellow-sync devices` and then `./mellow-sync revoke DEVICE_ID` with the full ID. This blocks the credential at the relay. To rotate the keys, finish removing the entry in **Linked devices** on a remaining browser. The preview allows 16 active entries, including a recovery code, and up to 256 key changes per relay.

## Keep a backup

From another terminal you can save a consistent snapshot while the relay runs. Use a new filename each time and keep an off-host copy in private storage.

```sh
./mellow-sync backup "$HOME/mellow-relay-01.sqlite"
./mellow-sync verify "$HOME/mellow-relay-01.sqlite"
```

The launcher uses SQLite’s [online backup API](https://www.sqlite.org/backup.html). Before publishing the file, the relay checks [database integrity](https://www.sqlite.org/pragma.html#pragma_integrity_check), references, stream positions and entry headers. Only a client with the keys can verify the encrypted contents. A recovery code cannot replace a missing database. A database backup alone cannot unlock your tabs.

## Restore to a new relay

**Stop the damaged relay. Keep its database, SQLite sidecar files and every browser profile.** An older snapshot can omit edits and still recognize a code or device you revoked later. Never put the old database back online. Offline edits stay on the original devices. Keep each local profile intact until you have compared its tabs with the restored copy.

You need a trusted standalone backup, the recovery code that was active when you made the backup and the password for every protected Space. Store the code separately from the database. If you replace or revoke a code, take a fresh backup. Older copies can still be opened with their original codes.

1. Choose a free port and find the new host’s Tailscale DNS name. Run `tailscale status --json | jq -r .Self.DNSName` on that host. Omit the final dot when you enter the address below.
2. On a **trusted x64 Linux computer**, extract the relay package. Replace the example hostname and port with the new host’s address. Choose an output directory that does not exist.

   ```sh
   ./mellow-rescue "$HOME/mellow-relay-01.sqlite" "$HOME/mellow-restored" \
       wss://relay.example.ts.net:9445/v1/live
   ```

3. Enter the recovery code and each requested Space password at the hidden prompts. The tool works offline. It reads the backup without changing it, creates a new relay identity and keys, then checks the restored contents by replaying them. A missing Space, incorrect password or failed check stops the restore.
4. **Keep `mellow-restored/recovery-code.txt` on the trusted computer.** Transfer only the `relay` subdirectory to the new host. Keep it private with mode `700` on the directory and `600` on the files. If the host is the same trusted computer, use the directory in place.
5. On the new host, adjust the path below and run the launcher from the extracted package. Use the same `MELLOW_RELAY_HOME` for future commands.

   ```sh
   export MELLOW_RELAY_HOME="$HOME/mellow-restored/relay"
   ./mellow-sync serve
   ```

6. In a fresh browser profile, choose **Sync → Link this device** and use the new code once. Verify the tabs, folders, split layouts and isolated Spaces before linking any other devices. The old device credentials and unused link codes cannot join the new relay.
7. Make a new recovery code and backup. Compare any newer work on the old devices manually. The restore does not merge later edits or recover local history, cookies, page sessions, downloads or drafts.
