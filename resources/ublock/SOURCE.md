# uBlock Origin's scriptlets and replacement files

`library.json` contains code from [uBlock Origin](https://github.com/gorhill/uBlock), Copyright (C) 2014-present Raymond Hill and contributors. Its licence is the GNU General Public License, version 3 or later. The full text is in `LICENSE.txt`. Ship that file, this file and `pin.json` beside `library.json` in every package.

The library is data that the browser loads from a separate file. Do not copy parts of it into Mellow Next's own source files.

## Where it comes from

`pin.json` names the release, the upstream commit, the address and SHA-256 of the source archive, and the SHA-256 of `library.json`. In that archive:

- `src/js/resources/` holds the scriptlets and their helper functions.
- `src/js/redirect-resources.js` and `src/web_accessible_resources/` hold the replacement files.

The code itself is unchanged. `build.mjs` only puts it in the JSON format that the `adblock` crate reads, and removes the comment block at the top of a replacement file, as uBlock Origin does when it loads one.

## How to rebuild it

Download the `archive` address from `pin.json`, then run this with Node 20 or later:

```sh
node resources/ublock/build.mjs ARCHIVE
```

It checks the archive, builds the library again and compares it with the shipped file. To move to another version, download the archive of that commit and run:

```sh
node resources/ublock/build.mjs ARCHIVE --write --commit FULL_COMMIT
```

Change `release` in `pin.json` by hand.

## Differences from uBlock Origin

- `click2load.html` is left out. It is a page of the extension and does not work outside it. A rule that names it only blocks the request.
- `adblock` has no field for the script world or for priority. The properties `world` and `priority` are in `library.json` for our own code; `adblock` ignores them.
- `adblock` never uses a replacement file that needs trust. That affects `google-ima-dai.js`.
- Every scriptlet whose name or alias starts with `trusted-` needs trust here. uBlock Origin 1.78.2 has no such mark on `trusted-prevent-xhr.js`.
