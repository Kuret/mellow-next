# The recorded corpus

Each folder under `pages/` is one page. `requests.json` lists what the page asked for, in the order the browser sent it. Nothing here needs the network.

## `requests.json`, format 1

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
| `url` | The full address |
| `method` | Left out for `GET` |
| `source` | The document that asked. Left out when that is `top`. For the first request, the document itself, pass an empty source |
| `via` | Index, from 0, of the request that redirected here. Left out for an ordinary request. A request redirects to one other at most |

A reader must refuse unknown fields and kinds. In Rust, use `mellow_probe::corpus::Page::read_all` and `Page::queries`.
