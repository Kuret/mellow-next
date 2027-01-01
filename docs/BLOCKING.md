# Blocking ads and trackers

Mellow Next blocks ads and trackers in every engine except Ladybird. Which blocker runs depends on the tab’s engine.

| Engine | Blocker |
|---|---|
| Chromium on Windows, Linux and macOS | Mellow’s built-in blocker |
| Gecko on Windows and Linux, and in the optional Gecko build for macOS | [uBlock Origin](BROWSER.md#choose-an-engine), which ships with the browser |
| WebKit on Linux, macOS, iPhone and iPad | WebKit content rules made from the same lists as the built-in blocker |
| GeckoView on Android | uBlock Origin in ordinary Spaces, after you [install it](BROWSER.md#choose-an-engine) |
| Android System WebView | The built-in blocker, with the [limits below](#limits-per-engine) |
| Ladybird | None |

## What is blocked

The built-in blocker uses [adblock-rust](https://github.com/brave/adblock-rust). It stops requests that match a list and hides matching elements on the page. It starts before the first page opens, also in Preview, isolated Spaces and protected Spaces.

## Lists

The built-in blocker uses [EasyList and EasyPrivacy](https://easylist.to/) and the [AdAway hosts](../crates/address/data/adaway.txt). They ship with Mellow Next and change only when you install a new version. See the [list credits](../crates/blocking/data/NOTICE.txt).

uBlock Origin in Gecko has its own lists and updates them itself.

## Custom rules

The built-in blocker has no custom rules. In Gecko, choose the shield, then **Extension dashboard**.

## Turn blocking off

Choose the shield in the sidebar. On a tab with the built-in blocker, **Turn off for this tab** reloads the page without blocking. In Gecko, choose **Open uBlock Origin** and press the large power button to turn it off for the site.

## Limits per engine

- **Chromium** · The blocker can’t see WebSocket connections. Chromium [has no way to report them](https://github.com/chromiumembedded/cef/issues/4419) to Mellow Next.
- **Android System WebView** · The blocker sees only the first address of a redirect. A redirected request can still reach a host the lists block. [Test it on your device](HARDWARE.md#check-android-webview-blocking).
- **WebKit** · The engine compiles the rules, which can take a few seconds on the first launch and after an update. It supports only part of the rules in the lists.

## Rules from uBlock Origin in Chromium

Some builds from December 2026 and January 2027 ran uBlock Origin in Chromium. Chromium now uses the built-in blocker. Your sign-ins stay, but Mellow Next no longer uses the lists, custom rules and site exceptions you set there.

To keep your own rules, save a copy **before** you update. In a Chromium tab of the old version, choose the shield, then **Extension dashboard → My filters → Export**. Do the same under **My rules** and **Trusted sites** if you changed those.

The old settings stay in the Chromium profile until you choose [Clear site data](BROWSER.md#site-data-on-this-device) in that Space. You can no longer open them in Mellow Next.
