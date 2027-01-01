# Use 1Password in Mellow Next

**Local test builds only.** This guide describes the optional desktop integration under review. Approval prompts and account access still need verification on each operating system. Use only made-up logins for testing. Leave real accounts disconnected.

[Manual sign-in mode](BROWSER.md#try-a-desktop-password-manager) works without the helper. On a phone, use system autofill. Check the website in each suggestion. Skip suggestions that show only the browser or a different website. See [Android Autofill](BROWSER.md#try-android-autofill).

## Set up a computer

1. In the 1Password desktop app, select your account or collection at the top of the sidebar. Under **Settings → Developer**, look for **Integrate with 1Password SDKs**. The integration needs this setting. Your organization may restrict it.
2. In an unlocked, encrypted Mellow Next profile, open **Settings → 1Password → Add account…**. Enter the account name exactly as it appears in the 1Password sidebar. Add each account separately.
3. Choose **1Password in this Space** to limit which accounts the Space can use. Ordinary Spaces start with all accounts. Isolated and protected Spaces start with 1Password off.
4. On an HTTPS sign-in page, open the key menu or press **Ctrl+Shift+P** (**⌘⇧P** on Mac). Check the website and port. Choose **Connect** for the account you want.

**Approval gives temporary access to the entire account**, including every vault you can use. Check the app and account in each prompt. Cancel if either is unfamiliar or you didn’t request this access. Each account needs separate approval. After ten minutes without a request to 1Password, you may need to approve access again.

## Fill a login

Choose a login to fill it. If the site asks for a password on a second page, choose **Continue with** followed by the login title. For a code, choose **Fill one-time code**. Check the fields before you sign in. The website can read them as soon as they’re filled, even before you submit the form.

- **Missing login** · Choose **Refresh**. Check the website and autofill behavior in 1Password. If only some vaults have loaded, the list may be incomplete. Use **Choose a login…** to search by title or website. Compare both websites before choosing **Fill once**.
- **Missing field** · Select the field and choose **Fill the selected field** if available. Otherwise, use manual sign-in mode.
- **Missing account** · Check the account name, the Space’s permissions and the desktop app’s developer setting. Unlock 1Password. If the helper is unavailable, use manual sign-in mode.
- **Passkeys, cards and addresses** · The desktop integration handles logins only.

## Save a new login

Before submitting the form, choose **Save the login I typed** where available. Check the website, account and vault, then choose **Save as new**. To change an existing login, edit it in 1Password. If you’re unsure whether a save succeeded, check the vault before trying again.

With **Suggest a password**, choosing **Save and fill** saves the login first. If you abandon sign-up, you can delete the unused login in 1Password. **Ask to save logins after I sign in** is optional. Ladybird can’t offer to save after sign-in.

## What stays on your device

To find matches, the helper reads vault names, login titles and websites. It requests usernames for visible results and may read a whole item to check the website and fields. Closing the panel clears the displayed login details. With save suggestions on, Mellow Next can hold a submitted login in memory for up to two minutes while you decide.

Mellow Next keeps protected website hints on this device, even after a restart. They stay until you clear them or disconnect the account. Someone using your unlocked browser may still see that a site has a possible match. A hint can be out of date and never authorizes a fill.

If you use sync, account names, Space permissions and sites you excluded from save suggestions sync in encrypted form. Website hints stay on this device. Mellow Next doesn’t sync your login details. 1Password may collect usage and error information. Your organization may keep activity records.

## Disconnect

Choose **Forget now** to disconnect and clear this Space’s website hints. To stop using an account, choose **Settings → 1Password**, select the account and choose **Remove account…**. Your logins stay in 1Password. Turning off SDK integration in 1Password also affects other apps that use it.

Mellow Next is not made, endorsed or supported by 1Password.
