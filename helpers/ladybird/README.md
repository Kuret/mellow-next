# Mellow Next · Offline Ladybird comparison

Try a trusted, static copy of a site with Ladybird, Chromium, Gecko and WebKit. Each run starts with temporary profiles on a private loopback network. Use test data and remove keys and private files before you start. The lab works without a browser account, sync server or source checkout.

Use x86-64 Linux with Bash, Python 3.12 or later, bubblewrap, Sway, swaymsg, grim, a software Vulkan driver such as Mesa Lavapipe and the usual Firefox and Chromium runtime libraries. For WebKit, install WebKitGTK 6.0 version 2.54.6 or later. Keep the whole folder together. Run `sha256sum --check --quiet SHA256SUMS` in this folder to check the extracted files.

## Save a comparison over SSH

Try the included trail guide, then replace `./example` with the directory containing your own `index.html`. Choose a new PNG file for each run.

```sh
./Mellow-Ladybird --site ./example --save ./engines.png
./Mellow-Ladybird --site ./example --engines Gecko Ladybird --zoom 125 --save ./pair.png
./Mellow-Ladybird --site ./example --engines WebKit Chromium Gecko Ladybird \
  --step click 280 340 --step scroll 145 595 720 --save ./ridge.png
```

The last command selects **Ridge** and scrolls the list. Count CSS pixels from the top left of the page in the leading pane. Repeat `--step` for up to 32 actions. Run `./Mellow-Ladybird --help` for the list. If a pane is left out, the launcher stops, saves the paused view, reports the step and engine and exits with status 1. Other panes may already have received the action. Check the saved image before continuing.

Add `--step differences` as the last step to highlight pixels that differ from the leader. The terminal shows how many pixels differ in each pane from the leader. Use `--step differences exact` to count every pixel difference, including alpha. In a live comparison, press **Ctrl+D** to capture the frames, **Space** to toggle highlights and **Escape** to return to the pages.

The page opens at `/case/compare`. Keep assets in the site directory and use relative or root-relative paths. You can follow links to other pages in that directory. For a single-page app, add `--spa` to start at `/` and load `index.html` for routes such as `/walks/ridge`. The lab accepts up to 2,048 files and folders, 16 MiB per file and 64 MiB total. Remove hidden files, special files and links. The lab blocks external requests.

## Compare page sizes

Start with a narrow layout, switch to a wide one and compare the results.

```sh
./Mellow-Ladybird --site ./example --step viewport 390 844 \
  --step viewport 1280 800 --step differences --save ./wide.png
```

Put `viewport` first to set the size before the page loads. Use widths from 160 to 1920 and heights from 120 to 1920, up to 2,304,000 pixels per page. The previews shrink to fit the window. Pixel counts use the original frames. Use `--step viewport fit` to fit each page to its pane again. In a live comparison, press **Ctrl+Shift+M** to try five presets.

## Test an app that calls an API

For a page that calls `fetch('/api/stops?walk=ridge')`, save the following as `responses.json` next to `dist`. Use made-up data. Any page in the comparison can request these responses.

```json
{
  "/api/stops?walk=ridge": {"json": ["North", "South"]},
  "/api/details": {"status": 503, "json": {"reason": "Offline"}},
  "/api/note": {"status": 204}
}
```

```sh
./Mellow-Ladybird --site ./dist --spa --responses ./responses.json --save ./offline.png
```

All engines get the same responses. The path and query must match exactly, including the order of the parameters. A different query on a listed path returns 404, even with `--spa`. GET returns the `json` value. HEAD returns only the headers. The lab rejects methods other than GET and HEAD and never contacts the real API.

The default status is 200. You can also use 201, 202, 204 or a status from 400 to 599. Omit `json` only for 204. Use 1 to 256 entries in a UTF-8 file of up to 1 MiB. Keep it outside the site directory. Use root-relative paths that don’t match any site file or `/case/compare`.

## Try linked input

In a Wayland session, run `./Mellow-Ladybird --site ./example --engines WebKit Chromium Gecko Ladybird`. Choose **Mirror clicks and typing**, then confirm. Select **Ridge** and scroll the list of stops. Watch for differences between the four panes. Use the sidebar to switch leaders. Press Escape to close.

Ladybird leads by default. To choose another combination, list Ladybird and at least one other engine after `--engines`. The first engine leads. To click in all four panes, put WebKit first. When another engine leads, WebKit can scroll and show pointer movement, but it can’t verify the page in time to accept a click.

To try the same text in all panes, choose **Mirror clicks and typing**, then **Insert “Café 42”**. Click in an empty text field outside a form in the leading pane. Press **Escape** to cancel. Over SSH, use `--step sample X Y` with the field’s coordinates. Each engine inserts the same sample text. The page can reject the edit. If input pauses, check which panes accepted it before resuming.

Choose **Use separately**, click a field and type made-up text. Only that pane gets the text. Ladybird ignores typing in password fields and has no paste command. The page can read what you type.

The `credits` folder contains the pinned versions, the Ladybird patches for text input, file selection and download approval, and license notices.
