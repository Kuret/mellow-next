#!/usr/bin/env python3
"""Configure uBlock Origin only in a fresh, disposable Firefox distribution."""

import json
import sys
from pathlib import Path

extension = "uBlock0@raymondhill.net"
install = {"installation_mode": "force_installed", "install_url": Path(sys.argv[2]).as_uri()}
options = {
    "toOverwrite": {
        "filterLists": ["user-filters"],
        "filters": [
            "/ads/*$script,xmlhttprequest,domain=127.0.0.1",
            "127.0.0.1##.ad-banner",
            "127.0.0.1##.mellow-policy-active",
        ],
    }
}
with open(sys.argv[1], "x") as f:
    json.dump(
        {
            "policies": {
                "DisableAppUpdate": True,
                "ExtensionSettings": {extension: install},
                "3rdparty": {"Extensions": {extension: options}},
            }
        },
        f,
    )
