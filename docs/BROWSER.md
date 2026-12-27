# Using the browser preview

## Find your way around

The desktop sidebar holds the navigation buttons, the current host, the rendering engine, Essentials, the tab tree and the Space switcher. On Windows the minimize, maximize and close buttons sit in the sidebar. Drag the empty part of that row to move the window. Try double-click, edge resize, the Windows snap menu and Alt+Space on a real PC. There is no separate title bar above the page.

On a phone, swipe from the sidebar edge or tap the edge handle. The address, new tab button and navigation controls are inside the sheet, near your thumb. Tap outside to dismiss it. On a wide Fold or tablet the sidebar can stay docked. Hold a tab for its menu. Changing screen width affects the visible panes locally.

| Desktop shortcut | Action |
|---|---|
| Ctrl+T | Open Finder for a new tab |
| Ctrl+L or Ctrl+K | Edit the current address or switch to an open tab |
| Ctrl+F | Find in the page |
| Ctrl+E | Set this tab’s engine or compare it with another engine |
| Ctrl+Shift+S | Split with an existing tab |
| Ctrl+N or Ctrl+Shift+N | Make a folder or a Space |
| F2 | Rename the selected tab |
| Ctrl+W or Ctrl+Shift+T | Close or reopen a tab |
| Ctrl+H | Open recent history on this device |
| Ctrl+B | Collapse or dock the sidebar |
| Ctrl+, | Open Settings |
| F11 | Toggle full screen |

Use Command on macOS. In Finder type `>` for commands. Suggestions come from local data. Submitting a search opens a results page. DuckDuckGo is the initial provider. The search results address, which can include the search text, syncs like any other tab address.

## Work with tabs

Drag desktop rows to reorder them, nest them in folders or add a tab to Essentials. Essentials follow you across ordinary Spaces. A split belongs to one Space, so moving a pane to Essentials removes it from the split. Choose a tab in the split to focus it locally. To put unrelated pages side by side, use **Split with…** and choose another tab. A divider change syncs on release.

The relay orders edits. Each device saves local changes while offline and replays them when it reconnects. A close wins over an older move or rename. Reopening creates a new tab ID. A remote close or navigation can leave a local copy of an edited document under **Recovered**. This depends on the renderer reporting the edit. The copy lives in memory. Treat quitting, hiding the session or a renderer crash as potential loss of unsaved text.

## Choose an engine

A tab override takes precedence over a Space default, then the global default, then the local platform choice. Essentials skip the Space default. The requested engine syncs even when the device uses a fallback. Changing a default or receiving a peer’s preference leaves live pages running.

| Build | Local engines and filtering |
|---|---|
| Linux and Windows with both helpers | Chromium through CEF by default. Gecko with full uBlock Origin is available from the engine picker. |
| macOS | CEF in the browser bundle. Native testing and additional engines are pending. |
| Android | GeckoView by default. Open **Page protections** to install the signed uBlock Origin extension. Chromium uses Android System WebView. |
| iOS and iPadOS | WKWebView with WebKit content rules. The device keeps other requested engines in the shared model. |

**Switch** reopens the last shared address. A desktop switch keeps the original renderer until the new one commits a GET and paints. Android waits for a successful, shareable page load. Sign-ins, submitted data and page history stay with the original session. **Compare with Gecko** or **Compare with Chromium** creates a second tab at that address and splits the current pane in one edit. It leaves the original renderer alone. Each tab can navigate independently from then on.

Each desktop page uses a temporary profile. Gecko loads the [signed uBlock Origin add-on](https://addons.mozilla.org/en-US/firefox/addon/ublock-origin/versions/) before the initial page request. Its shield opens the real popup and dashboard. Changes to dashboard settings last for that tab’s session. The picker, logger and extension updates still need testing. Android installs the pinned add-on on request and manages it in GeckoView. Chromium uses [adblock-rust](https://github.com/brave/adblock-rust) with [EasyList and EasyPrivacy](https://easylist.to/) for network rules and a subset of cosmetic rules. See the [list credits](../crates/blocking/data/NOTICE.txt) and [AdAway hosts](../crates/address/data/adaway.txt).

## Keep the preview separate

Use controlled HTTP or HTTPS pages. Avoid personal accounts. Test profiles store the key with the local files. The browser has no production key store, independent password-protected Spaces or signed update channel yet. Desktop helpers restrict downloads, file pickers, permissions and external protocols. Security features and coverage differ by engine. Verify sandboxing on each target before considering everyday use.

On Android a link from another app opens in Preview. Choose **Keep** to open its address in the selected Space or folder. The temporary session does not transfer. The iOS client has an incoming-link path, but default-browser distribution still needs Apple entitlements. Avoid making a test build the system default.

## Interface references

[Zen’s compact mode](https://docs.zen-browser.app/user-manual/compact-mode) informed the edge reveal and the narrow page frame. [Ardia’s sidebar](https://ardia.dev/docs/sidebar-and-tabs) and [desktop views](https://ardia.dev/press/) informed the spacing, unified tab tree and placement of window controls. Mellow uses its own artwork, mark and palettes with [Lucide icons](https://lucide.dev/license). System appearance is the starting point. Try Dusk, Graphite, Mist or Rose under Appearance. The wallpaper, sidebar position and width stay local.
