# Run your own sync relay

Use a fresh relay for one person. Your first browser creates the keys. Each device you approve gets its own credential. The relay stores encrypted edits and puts them in order. It can see when devices connect, the size and timing of updates, opaque IDs and which device approved another.

**Use disposable data in this preview.** Keep personal passwords, real browsing and existing profiles out of the test. Use the regular browser builds. The two-device test uses separate test profiles with keys on the host.

## Start the relay on Linux

You need an always-on x64 or ARM64 Linux host. Pick one setup.

| Setup | When to use it |
|---|---|
| [Direct TLS](#direct-tls) | Your devices share a LAN or can reach a [VPS with restricted access](#direct-tls-on-a-vps). No VPN is required. |
| [Tailscale](#tailscale) | All your devices can join the same tailnet. |
| [Docker](#docker) | You prefer a container. The image runs the direct TLS listener. |

**Keep the preview private.** We tested direct TLS between Linux and a Mac over Wi-Fi. The relay still needs an independent security review before you allow unrestricted connections from the public internet.

### Install the Linux tools

On the private downloads page, choose **Personal builds → Install a relay on Linux or Docker**. Review the installer and run the command shown there as your normal user. The command checks the installer’s SHA-256 checksum before running it. The installer detects the CPU, checks the archive and installs the tools in `~/.local/bin`. Get the command from a trusted source. To choose another directory, export `MELLOW_INSTALL_DIR` with an absolute path first.

If the host can’t reach the downloads page, copy `install.sh` and the matching `Mellow-Next-Relay-Linux-x64.tar.gz` or `Mellow-Next-Relay-Linux-arm64.tar.gz` into the same folder and run `sh install.sh --from .`. You can also extract the archive manually.

The examples below run from `~/.local/bin` or the extracted `Mellow-Next-Relay` directory. The installer leaves your settings and data alone. To upgrade this preview, take a [backup](#keep-a-backup), copy the latest command from the downloads page, run it and restart the relay. Run `init` or `init-direct` only for a new relay.

In a standalone package, `./mellow-relay-update status` shows `manual` or the release channel and build. If it shows a release channel, run `./mellow-relay-update check`. Back up the relay before using the suggested install command. A running relay keeps using the old version until you restart it.

### Tailscale

Install Bash 5, jq, flock, GNU coreutils and Tailscale. Sign your devices into the same tailnet. Enable MagicDNS and HTTPS for [Tailscale Serve](https://tailscale.com/docs/features/tailscale-serve). Allow only your devices to reach the host on that port. Pick an unused port between 1024 and 65535. The default is 9445.

```sh
tailscale serve status
./mellow-sync init 9445
./mellow-sync serve
```

Running `init` creates a private directory at `$XDG_DATA_HOME/mellow-next/relay` or `~/.local/share/mellow-next/relay` and prints the path to `setup-code.txt`. To choose another directory, set `MELLOW_RELAY_HOME` to an absolute path for every command. Use an empty directory on local storage.

Keep `serve` running. Over SSH you can use a dedicated tmux session and detach it. Press Ctrl+C in that session to stop the relay. To restart it, run only `./mellow-sync serve`. The launcher checks the saved hostname and port, starts a private Unix socket, then maps it with [Tailscale Serve](https://tailscale.com/docs/reference/tailscale-cli/serve). It leaves other mappings in place. Keep the hostname and port stable after connecting the first device.

### Direct TLS

The `mellow-relay` executable works without Bash, Tailscale or a separate TLS proxy. Replace the sample IP with a stable private address on the relay host that your devices can reach. Restrict access to your devices. Use a new directory.

```sh
RELAY_IP=192.168.1.8
./mellow-relay init-direct "$HOME/mellow-data" "$RELAY_IP:8443"
./mellow-relay serve-direct "$HOME/mellow-data" "$RELAY_IP:8443"
```

The address for `init-direct` goes into the setup code. It can be a DNS name or IP address with a port. The last argument to `serve-direct` is the IP and port to listen on. If you omit it, the relay listens on all IPv4 interfaces on port 8443. To restart, set the same IP and run only `serve-direct`. Protect `relay.key` and keep it with the original database.

For a new relay on a host with Bash and GNU coreutils, you can instead use `./mellow-sync init-direct HOST:PORT`. Set `MELLOW_LISTEN` to the local IP and port before each `./mellow-sync serve`. The default data directory is the same as for Tailscale. To manage the standalone example above with `mellow-sync`, run `export MELLOW_RELAY_HOME="$HOME/mellow-data"` first.

The direct listener uses TLS 1.3. Linking pins the full server key fingerprint. Compare the shorter **Server ID** on the host and in the browser before approving. Both sides authenticate with [raw public keys](https://www.rfc-editor.org/rfc/rfc7250.html). The direct connection requires [X25519MLKEM768](https://www.rfc-editor.org/rfc/rfc10024.html) for key exchange and ML-DSA-65 for signatures. [ML-DSA in TLS](https://datatracker.ietf.org/doc/draft-ietf-tls-mldsa/) is still a draft. Use matching builds. A proxy must pass TCP through unchanged. The Tailscale setup uses HTTPS through Tailscale Serve.

### Direct TLS on a VPS

Use an always-on Linux server with persistent local storage and a stable IPv4 address. You can use the IPv4 address directly or create a DNS A record that points to it. Mellow Next checks the relay’s own key. You don’t need a certificate, a web server or a VPN.

1. Keep SSH access open to your administrator account. Before starting the relay, configure the firewall to accept TCP port 8443 only from trusted public IP addresses. Check that you can still log in over SSH.
2. Log in as the non-root user who will run the relay. Copy the relay archive for the server’s CPU over SSH. Check its SHA-256 digest against the digest from your trusted source. Extract it once and leave the directory in place. The service uses its absolute path.
3. For a **new** relay, run the commands below from the extracted `Mellow-Next-Relay` directory. Replace `sync.example.org` with the address your devices will use. The listener binds to all local IPv4 interfaces behind the firewall.

```sh
./mellow-relay init-direct "$HOME/mellow-data" sync.example.org:8443
mkdir -m 700 "$HOME/mellow-backups"
unit=$(./mellow-relay service-unit "$HOME/mellow-data" 0.0.0.0:8443 \
  --daily-backups "$HOME/mellow-backups")
```

In the same shell, [install the generated systemd user unit](#install-the-unit) and enable lingering so the relay starts at boot without a login. [Link your first device](#connect-the-first-browser) using the Direct TLS row. Once it connects, run `./mellow-relay finish-direct "$HOME/mellow-data"` to remove the setup file. Save a [recovery code](#keep-a-recovery-code). [Daily backups](#keep-daily-backups) wait until a recovery code is active. Keep a verified backup off the server. After a reboot, check that a linked device can sync before you log in over SSH.

**When you change networks**, the address the firewall sees may change too. This can happen on mobile data or when a VPN routes your internet traffic. Sync pauses until you connect from an allowed address. Edits wait on the device. Add a new trusted address to the firewall before trying to link from it.

### Run the relay as a systemd user service

Use this option on a Linux host with [systemd user services](https://www.freedesktop.org/software/systemd/man/latest/systemd.service.html) to keep the relay running after you close your SSH session. Set up and test the relay first. Stop the foreground process with Ctrl+C. Keep the same data directory and use the same Linux account. You can skip this section if you use Docker.

Choose **one** of these commands to prepare the service. The Tailscale example uses the same `MELLOW_RELAY_HOME` as `init`. Direct TLS needs the IP address and port the relay should listen on.

```sh
# Tailscale
unit=$(./mellow-sync service-unit)

# Direct TLS
unit=$(./mellow-relay service-unit "$HOME/mellow-data" "$RELAY_IP:8443")
```

#### Install the unit

Inspect the unit with `printf '%s\n' "$unit"`. Check the paths and address. The unit contains no credentials. To install it, run the following in the same shell. This block stops if the unit file already exists.

```sh
(
  set -eC
  umask 077
  dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
  mkdir -p "$dir"
  test -n "$unit"
  printf '%s\n' "$unit" >"$dir/mellow-next-relay.service"
  systemctl --user daemon-reload
  systemctl --user enable --now mellow-next-relay.service
  systemctl --user status --no-pager mellow-next-relay.service
)
```

To start the relay at boot and keep it running after logout, check `loginctl show-user "$USER" -p Linger`. If it says `Linger=no`, you can run [`loginctl enable-linger "$USER"`](https://www.freedesktop.org/software/systemd/man/latest/loginctl.html). This keeps the user manager running for your whole account. The host may require administrator approval.

After updating the tools, use `systemctl --user restart mellow-next-relay.service`. Read recent logs with `journalctl --user -u mellow-next-relay.service -n 40`. To stop the service and disable automatic startup, run `systemctl --user disable --now mellow-next-relay.service`. This leaves the unit file, relay data and device links in place.

### Docker

[Load](https://docs.docker.com/reference/cli/docker/image/load/) the image archive on the host. Change `amd64` to `arm64` on ARM64. Replace the sample address with the private IP your devices will use. Check [Docker’s port publishing rules](https://docs.docker.com/engine/network/port-publishing/) and the host firewall before starting the container.

```sh
ARCH=amd64
RELAY_IP=192.168.1.8
IMAGE="mellow-next-relay:preview-$ARCH"
docker load -i "Mellow-Next-Relay-Docker-$ARCH.tar.gz"
docker volume create mellow-data
docker run --rm --network none --read-only --cap-drop=ALL \
  --security-opt=no-new-privileges -v mellow-data:/data \
  "$IMAGE" init-direct /data/relay "$RELAY_IP:8443"
docker run -d --name mellow-relay --restart unless-stopped \
  --read-only --cap-drop=ALL --security-opt=no-new-privileges \
  -v mellow-data:/data -p "$RELAY_IP:8443:8443" "$IMAGE"
```

Keep the [named volume](https://docs.docker.com/engine/storage/volumes/). The relay runs as user 65532 and stores the identity, database and first setup file in `/data/relay`. Use `docker stop mellow-relay` to stop and `docker start mellow-relay` to resume. To upgrade, back up the database, load the replacement image, stop and remove only the old container, then repeat the last `docker run -d` command with the same volume, address and updated image. Skip `init-direct`.

## Connect the first browser

1. Launch the regular app. On Windows, extract the whole ZIP and start `mellow-desktop.exe`. On Linux, run `./Mellow-Next` with your keyring unlocked. On Android, install the regular APK. Skip the demo launchers.
2. Open **Sync** in the sidebar of an ordinary Space. Choose **Link this device**. On desktop you can also press **Ctrl+L** and enter `> link this device`.
3. In a second private terminal, run the matching command in the table and scan the QR code with a supported phone. You can also paste the whole code from `setup-code.txt` and choose **Review code**. On Docker, [copy the file](https://docs.docker.com/reference/cli/docker/container/cp/) from `mellow-relay:/data/relay/setup-code.txt` into a private directory if you need to paste it.
4. Check the relay address. For direct TLS, also match the server ID with the one on the host. Choose **Start sync**.
5. Delete the setup file after linking, including any copies. With Docker, run `docker exec mellow-relay /mellow-relay finish-direct /data/relay`. Clear clipboard history that might contain the code. Keep codes out of shell arguments, screenshots, logs and chat.

| Setup | Show the QR code | Replace an expired code |
|---|---|---|
| Tailscale or `mellow-sync` | `./mellow-sync qr` | `./mellow-sync reissue` |
| Direct TLS | `./mellow-relay qr "$HOME/mellow-data"` | `./mellow-relay reissue-direct "$HOME/mellow-data"` |
| Docker | `docker exec -it mellow-relay /mellow-relay qr /data/relay` | `docker exec mellow-relay /mellow-relay reissue-direct /data/relay` |

Press Enter to hide the QR code. It disappears after a minute. You can show it again while the setup code is valid. The code expires after one hour. Reissuing it invalidates the previous code. Once a device joins, only a linked browser can add more devices.

Your local tabs stay in their own profile. Use **Switch to local tabs** or **Switch to synced tabs** in Sync. Finish downloads and save any drafts or recovered pages before switching. A browser with a test profile or an existing sync connection can’t link a second profile in the same data directory.

### Check a device’s sync status

After this device wakes or the network changes, Mellow Next checks the relay connection and sends any pending changes. If you chose **Work offline**, or if sync paused because of a problem, sync stays paused.

Open **Sync** to see how many changes are pending on this device. **Syncing** means the device is connected and still has changes to send or confirm. **Live** means the sidebar connection is open and this device has no sidebar changes left to send or confirm. **Server responded** shows how long ago this device heard from the relay. **Last upload** is how long the relay took to confirm one change. Another device may still need to receive and display it.

After five seconds, **Changes pending for** shows how long changes have been waiting. All three times start over when you reopen the profile. An unlocked isolated Space has its own status. At startup it waits for the connection for ordinary Spaces to verify the server. If the server is unreachable, the Space shows **Reconnecting** and keeps your changes on this device. If sync pauses, leave the profile intact and check the reason in **Sync** before reconnecting.

**Sync paused** can apply to a single Space. If a change arrives while the Space is locked and Mellow Next still can’t read it after you unlock, you can still see the last verified tabs and your own edits. Other Spaces continue to sync. Keep the affected profile and check for a newer browser build.

If the server’s identity changes or part of its history disappears, Mellow Next pauses sync across the profile. You can still browse and make local edits. Switching offline and back won’t clear the warning. Check that the original server and its current database are running before reopening the profile. If you only have a backup, [restore to a new relay](#restore-to-a-new-relay).

### Sync your browsing history

Upgrade the relay and keep the `mellow-rescue` tool from the same build before the new browsers start syncing visits. An older relay with 64 isolated or protected Spaces has no room for the visit stream. Tabs still sync, but history pauses.

Linked devices share [new visits in ordinary Spaces](BROWSER.md#search-your-history), including repeated visits. They travel separately from sidebar changes. **Sync** can show **Live** for tabs while history is still connecting, waiting to sync or paused. A new device can show its tabs before all its visits are searchable. If history pauses, keep the profile and check that your devices and recovery tools are up to date.

Clearing history removes synced visits from the list on each device with this update when it connects. An offline device can still show them until then. Check the clocks on devices that browse offline. Mellow uses visit times to distinguish older visits from new ones when a device reconnects after a clear. Encrypted records can remain in the relay log and backups.

### Check when other devices draw an edit

1. On each device, open the same ordinary Space. In **Sync**, choose **Check sync timing**, then **Start 2-minute check**. The option appears when the browser and the connected relay both support it.
2. Keep **Sync check** visible in each sidebar and the same tab visible on every screen. Choose a quiet page that won’t change its title during the check. Rename the tab and wait for the other screens to show the new name.
3. On the device where you renamed the tab, open **Check sync timing** again. With five devices, look for **4 of 4 replied**. If you see **3 of 4 replied**, one device hasn’t replied. If you see **3 of 3 replied**, one device wasn’t in the check when the relay saved the edit. Start the check again on that device before the next edit.

**Slowest** appears once every other device in the check has replied. The clock starts when this device begins saving the edit, including any wait for local storage, and stops when the last reply arrives. That includes the return trip. Older relays can report individual times without a device count. In that case **Up to** is the slowest reply received so far. A reply means the browser drew the revision number in its sidebar. It can’t tell you when the screen showed the change or whether the tab was visible. Use a camera to measure the delay between the gesture and the visible change.

**Check sync timing** shows only the latest local edit. To review several edits, choose **Copy timing report** before the check ends. Paste the report into a text editor or spreadsheet. It lists up to 32 recent edits from this device in order, even those with no replies. **Expected** counts the other devices in the check at that edit. **Missing** counts how many of those replies were still outstanding when you copied the report. Each row also gives the revision, reply count and each viewer’s time in milliseconds. `V1 82` means the first viewer replied in 82 ms. The same viewer number means the same device within one report. A new copy can number them differently. The report leaves out device IDs, tab names and addresses.

**Unconfirmed** means this device hasn’t received a revision number for that edit. A dash marks an unavailable value. **Slowest** shows a dash unless at least one reply was expected and all of them arrived. A hidden sidebar can reply when you reveal it if the revision is still current. A later edit can replace a revision before every sidebar draws it. Wait for replies between edits to measure each one.

The check stops after two minutes or when this device disconnects. You can also choose **Stop check** on each device. Stopping clears the readings in Mellow Next. Anything you copied stays on your clipboard. The relay forwards the timing signals without saving them. Isolated Spaces don’t take part.

### Copy local tabs into sync

Linking a device leaves its existing tabs in the local profile. To copy an ordinary Space or Essentials, switch to synced tabs and open **Sync → Copy local tabs**. Choose one ordinary Space or **Essentials**. Check the names and full addresses, including any private information in the links. Choose **Copy to sync** to confirm.

The first copy creates a new Space. If the name is taken, look for `(local)` or `(local 2)` after it. New tiles go straight into your synced Essentials. Select a copied tab to load it. Once it’s on screen, it follows [address changes from other devices](BROWSER.md#when-two-devices-change-the-same-tab).

You can repeat the copy to add new tabs and folders. It leaves previously copied items alone, even if you renamed or closed them in sync. If you moved a copied folder to another Space or closed it, new items in that folder are skipped. A split comes across when all its tabs are new. A tab’s engine choice and a new Space’s engine setting are copied too.

The original tabs, the local profile’s history, sign-ins, drafts and this device’s engine default stay on the device. Isolated and protected Spaces stay out of the copy. You can copy while offline. Changes will sync when you reconnect.

## Add a phone or computer

1. On a linked device, choose **Sync → Add a device → Create link code**. Keep the screen private. The code lasts ten minutes.
2. On the new device, choose **Sync → Link this device**. Scan the QR code on a supported phone or paste the code. Match the address and the server ID, if shown, with the linked device, then choose **Request access**.
3. On the linked device, wait for the request. Enter the eight digits shown on the new device. Approve only a request you just started.
4. Keep setup open on both devices until the new device connects. Then open a test tab on either device. The other sidebar should show it without loading the page until you select it.

If you leave setup, open **Sync** again and choose **Add a device** or **Link this device** as before. If you see **Resume**, choose it to finish connecting. To check without waiting, use **Check for request** on the linked device or **Finish linking** on the new one. After approval, **Check connection** confirms that the new device has joined.

On the first sync, Mellow Next can start from an encrypted copy of your tabs, folders and splits, then catch up on recent changes. After a long time offline, it checks the last edit this device saved, uses a newer copy when it can verify one and sends your offline edits. If it can’t verify the copy, it reads the missing edits from the relay. The sidebar can update in stages. Open pages wait for sync to catch up before following a changed address.

Each isolated Space has its own encrypted copy of its tabs, folders and splits. A protected Space still needs its password. Sign-ins, cookies, drafts and visits in isolated or protected Spaces stay on the original device. Keep the updated app installed once a device has used an encrypted copy. Older versions may be unable to reopen that profile.

## Keep a recovery code

This step is optional. On a linked device, choose **Sync → Recovery code → Create recovery code**. Store the code somewhere you can reach if you lose every device. After **Done**, the browser won’t show it again. Anyone with the code and access to your relay can use it once. Remove an unused or exposed code in **Linked devices**.

On a fresh installation, choose **Link this device**, paste or scan the recovery code, check the relay address and choose **Use recovery code**. Create a new code after recovery. You can recover synced tabs, visits in ordinary Spaces and passwordless isolated Spaces while the relay is intact. Protected Spaces still require their own passwords. Unsynced edits, cookies, local history and form drafts stay on the original device.

## Change the direct TLS server key

Use this for a planned server key change on the same relay. You keep the database, device links and recovery code. Pending link codes expire. Each device stays disconnected until you approve the new key on that device. A key change cannot repair a compromised relay or restore a missing database. Skip this section for Tailscale Serve.

1. [Back up the relay](#keep-a-backup). Update the relay and browsers before you change the key. Older relay builds cannot open the upgraded database. Older browsers cannot use a device profile once it accepts a new server key. Link the first device before changing the key. If a browser is still saving its device key or recovery code, finish that step first.
2. On the relay host, run the pair of commands for your setup in a trusted terminal. The relay can stay running. Use `server-code` instead of `server-qr` to print a code you can paste.

   ```sh
   # Linux launcher
   ./mellow-sync renew-direct
   ./mellow-sync server-qr

   # Standalone installation
   ./mellow-relay renew-direct "$HOME/mellow-data"
   ./mellow-relay server-qr "$HOME/mellow-data"

   # Docker
   docker exec mellow-relay /mellow-relay renew-direct /data/relay
   docker exec -it mellow-relay /mellow-relay server-qr /data/relay
   ```

3. In an ordinary Space on **each device**, choose **Sync → Update server key**. Scan or paste the code and choose **Review server key**. Compare the new address and server ID with those in the trusted terminal. Cancel if either differs. Never use a code from a website or an unsolicited message.
4. Choose **Confirm server key change**. The browser checks that the relay still recognizes this device and its saved sync history, including locked Spaces. It resumes sync and sends pending edits only after the check passes. If the check fails, keep the local profile and check the relay before trying again.

If a device missed several changes, add the **current** server ID shown on that device to the end of the `server-qr` or `server-code` command for your setup. Include the hyphens. For example, with the Linux launcher, run `./mellow-sync server-qr OLD_ID`.

To use an older recovery code, enter it on a fresh installation. On **Recover personal sync?**, choose **Update server key**. Check the new address and server ID as above, confirm the change and finish recovery.

To change the address too, pass `HOST:PORT` to `renew-direct`. With `mellow-sync`, put it after the command name. With `mellow-relay` or Docker, put it after the directory. This changes the address shared with devices. Adjust the listening address, port mapping or service separately if needed. If a key change was interrupted, restart the relay with its existing data directory and repeat the `server-qr` command for your setup. Keep the files together and leave `relay.key` and `next-key` alone.

## Remove a lost device

Open **Sync → Linked devices** on another device. Match the platform and the first eight characters of its ID. Remove the lost device. This blocks its credential and changes the keys for future edits. Offline devices receive the change when they reconnect. Data already on the lost device can’t be erased remotely.

If you only have SSH access, run `./mellow-sync devices` and then `./mellow-sync revoke DEVICE_ID` with the full ID. This blocks the credential at the relay. To rotate the keys, finish removing the entry in **Linked devices** on a remaining browser. The preview allows 16 active entries, including a recovery code, and up to 256 key changes per relay.

## Keep a backup

From another terminal you can save a consistent snapshot while the relay runs. Use a new filename each time and keep an off-host copy in private storage.

```sh
./mellow-sync backup "$HOME/mellow-relay-01.sqlite"
./mellow-sync verify "$HOME/mellow-relay-01.sqlite"
```

For the standalone direct TLS example, use the relay executable in place of the launcher.

```sh
./mellow-relay backup "$HOME/mellow-data/relay.sqlite" "$HOME/mellow-relay-01.sqlite"
./mellow-relay verify "$HOME/mellow-relay-01.sqlite"
```

For Docker, pick a new filename in the volume and a new destination on the host. Keep a copy outside the volume.

```sh
umask 077
docker exec mellow-relay /mellow-relay backup /data/relay/relay.sqlite /data/backup-01.sqlite
docker exec mellow-relay /mellow-relay verify /data/backup-01.sqlite
docker cp mellow-relay:/data/backup-01.sqlite "$HOME/mellow-relay-01.sqlite"
```

The relay uses SQLite’s [online backup API](https://www.sqlite.org/backup.html). Before publishing the file, the relay checks [database integrity](https://www.sqlite.org/pragma.html#pragma_integrity_check), references, stream positions and entry headers. Only a client with the keys can verify the encrypted contents. A recovery code cannot replace a missing database. A database backup alone cannot unlock your tabs.

### Keep daily backups

Daily backups are optional. First [save a recovery code](#keep-a-recovery-code) and store it separately. Choose a directory on a local disk with room for at least eight copies of the database. The relay user must own the directory and have exclusive access to it.

```sh
mkdir -m 700 "$HOME/mellow-backups"
./mellow-sync serve --daily-backups "$HOME/mellow-backups"
```

For direct TLS, add `--daily-backups "$HOME/mellow-backups"` after the listener address in the `serve-direct` command. To use a systemd user service, add the same option at the end of the `service-unit` command before generating the unit.

The relay checks at startup and every 15 minutes. It saves one verified copy each day in UTC and another when it detects a new recovery code. Without an active recovery code, it waits. **The relay keeps the seven newest automatic copies.** A new copy must pass the checks before the oldest one can be removed. Manual backups stay separate. If the disk fills up or a check fails, look in the relay logs. The relay retries while sync continues.

```sh
./mellow-sync list-backups "$HOME/mellow-backups"
```

For Docker, add `serve-direct /data/relay --daily-backups /data/relay` after `"$IMAGE"` on the line that starts the container. This keeps the copies in the same volume. List the files with the following command and use `docker cp` as above to take a copy out of the volume.

```sh
docker exec mellow-relay /mellow-relay list-backups /data/relay
```

**Keep a separate copy off the relay host.** Use the recovery code that was active when the relay saved that file. Keep the passwords or key files for protected Spaces too. The list shows file paths. Use `verify` to check a file and `mellow-rescue --check` to verify the encrypted contents.

### Check the encrypted contents

On a trusted x64 or ARM64 Linux computer, run the following command from the relay package. Use a copy of the backup and the recovery code that was active when you made it.

```sh
./mellow-rescue "$HOME/mellow-relay-01.sqlite" --check
```

Enter the recovery code and each protected Space’s password at the hidden prompts. `mellow-rescue` reads every encrypted edit and rebuilds the tab lists in memory. It prints a line such as `Verified 76 edits in 3 streams.` Ordinary Spaces share one stream for tabs. Each isolated or protected Space adds its own stream. Synced visits use one more stream. Older versions of `mellow-rescue` can’t check or restore backups that include that stream. This check works offline, leaves the backup unchanged and doesn’t use up the recovery code. A successful check can’t tell you whether another device has newer edits.

### Save a key for a protected Space

**Optional.** You need the Space password to make a key file. Do this before you lose the password. The file lets you restore that Space from a backup without its original password. You still need the backup’s recovery code and a password or key file for every other protected Space.

For **Protected Space 1**, choose a new file on private offline storage. Change the number to match the browser’s label. The example uses a drive mounted at `/media/private`.

```sh
./mellow-rescue "$HOME/mellow-relay-01.sqlite" --save-space-key 1 /media/private/space-1.key
./mellow-rescue "$HOME/mellow-relay-01.sqlite" --check --space-key /media/private/space-1.key
```

Keep the file private, with mode `600` on a Linux filesystem. Store it separately from both the backup and the recovery code. Never upload it to your relay. **You can’t revoke a copy.** It works with earlier and later backups of the same Space on the same relay, even after changing the relay’s TLS key. Each backup still requires its own valid recovery code.

To restore, append `--space-key /media/private/space-1.key` to either restore command below. Repeat `--space-key FILE` for each key file. Your original browser and relay keep their old passwords. After moving to the restored relay, make a fresh backup and new Space key files.

## Restore to a new relay

**Stop the damaged relay. Keep its database, SQLite sidecar files and every browser profile.** An older snapshot can omit edits and still recognize a code or device you revoked later. Never put the old database back online. Offline edits stay on the original devices. Keep each local profile intact until you have compared its tabs with the restored copy.

You need a trusted standalone backup, the recovery code that was active when you made the backup and the password or [key file](#save-a-key-for-a-protected-space) for every protected Space. Store the code separately from the database. If you replace or revoke a code, take a fresh backup. Older copies can still be opened with their original codes.

Use the `mellow-rescue` tool supplied with this build or a compatible newer version. A restore brings back the visits in the backup, including any you cleared after taking it.

1. Choose a new address or free port. For Tailscale, run `tailscale status --json | jq -r .Self.DNSName` on the new host. Omit the final dot when you enter the address below.
2. On a **trusted x64 or ARM64 Linux computer**, run one command from the relay package. Replace the example address. Choose an output directory that does not exist.

   ```sh
   # Tailscale
   ./mellow-rescue "$HOME/mellow-relay-01.sqlite" "$HOME/mellow-restored" \
       wss://relay.example.ts.net:9445/v1/live

   # Direct TLS
   ./mellow-rescue "$HOME/mellow-relay-01.sqlite" "$HOME/mellow-restored" \
       --direct 192.168.1.8:8443
   ```

3. Enter the recovery code and each requested Space password at the hidden prompts. If you restore a Space with a key file, choose and confirm a new password for that Space. The tool works offline. It reads the backup without changing it, creates a new relay identity and keys, then checks the restored contents by replaying them. A missing Space, incorrect password, mismatched key file or failed check stops the restore.
4. **Keep `mellow-restored/recovery-code.txt` on the trusted computer.** Transfer only the `relay` subdirectory to the new host. Keep it private with mode `700` on the directory and `600` on the files. If the host is the same trusted computer, use the directory in place.
5. On the new host, use the restored directory. Adjust the path and IP below. For Tailscale, omit the `MELLOW_LISTEN` line. Use the same settings for future commands. You can restore a Docker backup on Linux with the direct TLS commands. Docker is optional for that restore.

   ```sh
   export MELLOW_RELAY_HOME="$HOME/mellow-restored/relay"
   export MELLOW_LISTEN=192.168.1.8:8443
   ./mellow-sync serve
   ```

6. In a fresh browser profile, choose **Sync → Link this device** and use the new code once. Verify the tabs, folders, split layouts and isolated Spaces before linking any other devices. The old device credentials and unused link codes cannot join the new relay.
7. Make a new recovery code and backup. Compare any newer work on the old devices manually. The restore does not merge later edits or recover local history, cookies, page sessions, downloads or drafts.
