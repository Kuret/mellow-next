# Use 1Password in Mellow Next

**Local test builds only.** This guide describes the optional desktop integration under review. Approval prompts and account access still need verification on each operating system. Use only made-up logins for testing. Leave real accounts disconnected.

[Manual sign-in mode](BROWSER.md#try-a-desktop-password-manager) works without the helper. On a phone, use system autofill. Check the website in each suggestion. Skip suggestions that show only the browser or a different website. See [Android Autofill](BROWSER.md#try-android-autofill).

## Set up a computer

1. In the 1Password desktop app, select your account or collection at the top of the sidebar. Under **Settings → Developer**, look for **Integrate with 1Password SDKs**. The integration needs this setting. Your organization may restrict it.
2. In an unlocked, encrypted Mellow Next profile, open **Settings → 1Password**. Choose [**Find accounts…**](#find-accounts) or **Add account by name…**. If you add an account by name, enter the account name exactly as it appears in the 1Password sidebar. Add each account once, using either method.
3. Choose **1Password in this Space** to limit which accounts the Space can use. Ordinary Spaces start with all accounts. Isolated and protected Spaces start with 1Password off.
4. On an HTTPS sign-in page, choose the key beside the focused sign-in field, open the key menu, or press **Ctrl+Shift+P** (**⌘⇧P** on Mac). Check the website and port. Choose **Connect** for the account you want.

**Approval gives temporary access to the entire account**, including every vault you can use. Check the app and account in each prompt. Cancel if either is unfamiliar or you didn’t request this access. Each account needs separate approval. After ten minutes without a request to 1Password, you may need to approve access again.

### Find accounts

**Find accounts…** needs [1Password CLI](https://www.1password.dev/cli/get-started). Mellow Next runs `op account list` only when you choose **Find accounts…** or **Find again**. The command lists the accounts on this device and doesn’t read your vaults. Choose an account, check its email address and sign-in address, then choose **Use this account on this device**.

Mellow Next saves only the 1Password account ID, and the account appears under that ID in Settings. If you use sync, the ID syncs to your other devices in encrypted form, and each device asks you to choose **Use this account on this device**. The email address, the sign-in address and the accounts you didn’t choose aren’t saved.

Mellow Next looks for 1Password CLI only in these locations:

- **Linux** · `/usr/bin/op` or `/usr/local/bin/op`, owned by root
- **Mac** · `/usr/local/bin/op` or `/opt/homebrew/bin/op`
- **Windows** · `C:\Program Files\1Password CLI\op.exe`. A WinGet installation may be somewhere else.

If 1Password CLI is installed somewhere else, or two people use the same 1Password account on this device, choose **Add account by name…**.

## Fill a login

With several accounts, choose the key beside the focused sign-in field and choose **Fill** for a username or account. Only that account needs approval. Mellow Next checks the live login before filling. If it can’t confirm a single match, choose from the list. If there’s no hint, choose **Connect**. With one account confirmed on this device, opening the login panel checks that account for changes. Use **Choose a login…** to search by title or website even when no logins match the site.

On desktop, filling works only in the main page over HTTPS. For embedded forms and linked comparisons, use manual sign-in mode where available.

Ladybird needs a build that can fill forms. In a compatible build, select a field in the main sign-in form before opening **Password manager**. Standard Ladybird builds don’t offer 1Password. Ladybird can’t save typed logins.

Choose a login to fill it. If the site asks for a password on a second page, choose **Continue with** followed by the login title. For a code, select the one-time code field and choose **Fill one-time code**. Check the login title before you fill it. Check the fields before you sign in. The website can read them as soon as they’re filled, even before you submit the form.

- **Missing login** · Choose **Refresh**. Check the website and autofill behavior in 1Password. If only some vaults have loaded, the list may be incomplete. Compare both websites before choosing **Fill once**.
- **Missing field** · Select the field and choose **Fill the selected field** if available. Otherwise, use manual sign-in mode.
- **Missing account** · Check the account name, the Space’s permissions and the desktop app’s developer setting. Unlock 1Password. If the helper is unavailable, use manual sign-in mode.
- **Passkeys, cards and addresses** · The desktop integration handles logins only.

## Save a new login

On supported sign-up forms, choose **Suggest a password**, check that the website and vault are correct, then choose **Save and fill**. Mellow Next saves the new login before filling the form. If you abandon sign-up, you can delete the unused login in 1Password. If you’re unsure whether a save succeeded, check the vault before trying again.

## Save a login you typed

In Chromium, Gecko or WebKit, turn on **Settings → 1Password → Ask to save logins after I sign in**. On a supported HTTPS page, enter your username and password and submit the form. If the form disappears without loading a new page, Mellow Next can offer to save the login.

Choose **Save…**, pick a vault and check the website, account and vault. Choose **Save as new** to create the login. Nothing is written to 1Password until you confirm. Choose **Not now** to dismiss the offer or **Never for this site** to stop future offers for that site in this Space.

The offer lasts up to two minutes. It disappears if you leave the tab or load a new page. In WebKit, you can also select a field before submitting, open **Password manager** and choose **Save the login I typed**. If signing in opens another page or you need to update an existing login, use the 1Password app.

## What stays on your device

To find matches, the helper reads vault names, login titles and websites. It requests usernames for visible results and may read a whole item to check the website and fields. Closing the panel clears the displayed login details.

Under **Settings → 1Password → Remember hints on this device**, choose what you can see before connecting.

- **Don’t remember** keeps no hints. Choose an account to see its current logins.
- **Websites only** (the default) shows which accounts might have a login for this site, without showing usernames.
- **Websites and usernames** also remembers usernames from matches you’ve seen. Choose a username to fill the matching login. Anyone using your unlocked profile can see these names.

Mellow Next encrypts hints on this device. They survive restarts and don’t expire. When stored hints fill up, newer ones replace older ones. Changing the setting clears hints in every Space on this device. A hint can be out of date. Mellow Next checks the live login before filling and never caches passwords or one-time codes.

If you use sync, account names or IDs, Space permissions and sites you excluded from save suggestions sync in encrypted form. Hints and the setting for them stay on this device. Mellow Next doesn’t sync your login details. 1Password may collect usage and error information. Your organization may keep activity records.

## Disconnect

Choose **Forget now** to disconnect and clear this Space’s hints. To stop using an account, choose **Settings → 1Password**, select the account and choose **Remove account…**. Your logins stay in 1Password. Turning off SDK integration in 1Password also affects other apps that use it.

Mellow Next is not made, endorsed or supported by 1Password.
