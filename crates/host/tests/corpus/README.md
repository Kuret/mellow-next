# The shared blocker tests

Every engine blocks with the same core but enforces it differently. This suite runs the same pages through each engine and compares the results. It never uses the network.

| What | Where | Needs |
|---|---|---|
| **Fixture site**: 21 small pages, one per feature | `mellow_probe::blocking` | A helper |
| **Start gate**: a page that no helper may ask for before the rules are in use | `mellow_probe::blocking::Gate` | A helper |
| **Corpus**: 40 recorded pages and one made by hand | `pages/` | Nothing for the core, `tools/replay.sh` for an engine |
| **Budgets**: time and memory | `mellow_probe::budget`, `budgets.rs` | A helper and a quiet machine |

## Run it

```sh
# The core's answers for the corpus. Less than a second with --release.
cargo test --release -p mellow-probe --test core_replay

# One engine. Set the variable that its file in engines/ names.
export MELLOW_CEF_OSR=/path/to/mellowcef
cargo test -p mellow-host --test corpus -- --ignored chromium:: --skip recorded_pages --skip budget
FIXTURE=redirect cargo test -p mellow-host --test corpus -- --ignored chromium::with_filtering

# The recorded pages in that engine. Linux, with unshare and certutil.
cargo test -p mellow-host --test corpus --no-run
crates/host/tests/corpus/tools/replay.sh <the test binary> --ignored chromium::recorded_pages
PAGES=nos,nu crates/host/tests/corpus/tools/replay.sh <the test binary> --ignored chromium::recorded_pages
# With CORPUS_OFF=1 every rule must show up as a difference.

# Prove the fixtures themselves in a plain Chromium. Node 22 or later.
cargo build -p mellow-probe --example blocking-site
node crates/host/tests/corpus/tools/reference.mjs target/debug/examples/blocking-site
```

`without_filtering` is as important as `with_filtering`: it proves that each signal can also show the opposite.

## Connect an engine

Each engine has one file in `engines/` that implements `Engine` and `Running`. The comments in `engines.rs` say what each function must do. `engines/chromium.rs` is a complete example.

For tests that aren't in Rust, run `cargo run -p mellow-probe --example blocking-site`. The first line of output has the address. `/suite.json` lists the fixtures, `/rules/standard.txt`, `/rules/trusted.txt` and `/rules/stop.txt` are the lists, `/open/<fixture>` opens a page and `/visit/<id>/check?filtering=on&engine=webview` returns what went wrong. Pass the page port and the frame port, for example to forward them to a device. Use `--loopback` if the device's resolver doesn't know `*.localhost`.

**How the origins differ:** browsers treat `localhost` as a public suffix, so `page.localhost` and `ads.localhost` are different sites. The pages and the third party also use different ports. An engine with a process per site gives `frame.localhost` its own process.

## Add a fixture page

1. Write `crates/probe/src/blocking/pages/<name>.html`. Put `@lib` in its script and call `run({ part: async () => 'loaded' }).then(finish)`.
2. Add a `Fixture` to `crates/probe/src/blocking/fixtures.rs` with its rules and parts. Put the page's name in every path of a rule, so no rule touches another page.
3. Give each part an outcome without filtering and one with it. Add a part that must always load.
4. Run the tests of `mellow-probe`. They check the rules against `adblock` and against the core. Then run `reference.mjs`.

## Declare a limit

An engine that can't do something declares it. The test then expects exactly that, and fails when the engine turns out to do better.

- **Fixtures:** a line in `crates/probe/src/blocking/limits/<engine>.txt`, such as `websocket/socket: unfiltered | Stock CEF never shows WebSocket connections`. The outcome is `unfiltered`, `blocked` or, for `stop` only, `requested`.
- **Corpus:** a line in `expectations/<engine>.txt`, such as `* websocket *: blocked -> allowed | The same reason`. It names the page, the kind and the address, then the core's outcome and the engine's. The page, the kind and the address can be `*` or contain it. A line that no page needs fails a full run.

Don't declare something that is only unfinished.

## The corpus

Each folder in `pages/` is one page. `requests.json` lists what the page asked for, in the order the browser sent it.

```json
{
 "format": 1,
 "id": "sample-news",
 "group": "sample",
 "top": "https://www.nieuws.example/binnenland/artikel",
 "recorded": null,
 "requests": [
  {"kind":"document","url":"https://www.nieuws.example/binnenland/artikel"},
  {"kind":"fetch","url":"https://api.nieuws.example/v1/zoek","method":"POST"}
 ]
}
```

| Field | Meaning |
|---|---|
| `id` | The name of the folder |
| `group` | `dutch`, `international`, `fragile` or `sample`. Samples are made by hand and don't count towards the 40 pages |
| `top` | The top-level page, used as `Query::top` for every request |
| `recorded` | `YYYY-MM-DD`, or `null` for a sample |
| `kind` | The name of a `Kind` in lower case: `document`, `frame`, `script`, `style`, `image`, `font`, `media`, `fetch`, `object`, `ping`, `popup`, `websocket`, `other` |
| `url` | The full address, scrubbed |
| `method` | Left out for `GET` |
| `source` | The document that asked. Left out when that is `top`. For the first request, which is the document itself, `Query` gets an empty source |
| `via` | Index, from 0, of the request that redirected here. Left out for an ordinary request. A request redirects to at most one other |

A reader must refuse unknown fields and kinds. In Rust, use `mellow_probe::corpus::Page::read_all` and `Page::queries`.

- `page.html` has the tags, ids and classes of the page, without text.
- `verdicts.txt` has the core's answer for every request that isn't allowed, with the lists in `resources/lists`, compiled for Gecko. After an intended change, run `CORPUS_UPDATE=1 cargo test -p mellow-probe --test core_replay` and read the difference.

Two files sit beside `pages/`. `lists.txt` has the id and checksum of each list that the answers belong to. `sites.json` has the 40 sites, with the reason for each.

A replayed page repeats its requests from a local server. It can't repeat popups and requests of the kind `other`. It can't tell a blocked frame or ping from a replaced one.

### Record a page

Recording does use the network. It runs one headless browser with an empty profile, never signs in and never clicks. Some sites refuse such a browser. Choose another site then.

```sh
cargo build -p mellow-probe --example corpus-import
node crates/host/tests/corpus/tools/record.mjs target/debug/examples/corpus-import nos nu
```

**Personal data:** the recorder sends its result straight to `corpus-import`, which scrubs it before anything is stored. Cookies, headers, bodies and text are never recorded. `crates/probe/src/corpus/scrub.rs` keeps only what is clearly harmless:

- Values in an address stay if they are short numbers or read as words. Values of fields such as `id`, `email` or `geocode` never stay.
- Random strings, long numbers, coordinates and region codes go, also from paths and host names. The registered domain stays.
- Words in the names of pictures, articles and frames go unless a rule could look for them, because they can be somebody's name.

Rules can't find everything. Before you commit a recording, read the values that are left, and check whether they show where you were: sites look up a place from the IP address. If you find something, tighten the scrubber, run `corpus-import <pages> --again`, and write the scrubber test with an invented value, never with what you found.
