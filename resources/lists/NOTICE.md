# Filter lists that ship with Mellow Next

These are unchanged copies of public filter lists, with their `!#include` files put in place. Mellow Next uses them until it has downloaded newer ones. They are data in separate files, with their own licences. Ship this whole folder.

| File | List | Authors and source | Licence |
|---|---|---|---|
| `easylist.txt.gz` | EasyList | The EasyList authors, <https://easylist.to/> | GPL-3.0 or later, or CC BY-SA 3.0 or later |
| `easyprivacy.txt.gz` | EasyPrivacy | The EasyList authors, <https://easylist.to/> | GPL-3.0 or later, or CC BY-SA 3.0 or later |
| `ubo-ads.txt.gz` | uBlock filters | uBlock Origin contributors, <https://github.com/uBlockOrigin/uAssets> | GPL-3.0 |
| `ubo-badware.txt.gz` | uBlock filters – Badware risks | uBlock Origin contributors, same address | GPL-3.0 |
| `ubo-privacy.txt.gz` | uBlock filters – Privacy | uBlock Origin contributors, same address | GPL-3.0 |
| `ubo-quick.txt.gz` | uBlock filters – Quick fixes | uBlock Origin contributors, same address | GPL-3.0 |
| `ubo-unbreak.txt.gz` | uBlock filters – Unbreak | uBlock Origin contributors, same address | GPL-3.0 |
| `adguard-dutch.txt.gz` | AdGuard Dutch, which includes EasyList Dutch | AdGuard and the EasyList authors, <https://github.com/AdguardTeam/AdguardFilters> | GPL-3.0 |

The licence texts are in `GPL-3.0.txt` and `CC-BY-SA-3.0.txt`. `seed.json` records the address, download time and SHA-256 of each list, and the address and SHA-256 of every file it was made from.

Replace the copies before a release. This needs a network connection:

```sh
cargo run --release -p mellow-filters --features tools --example lists -- seed resources/lists
cargo test -p mellow-filters
```
