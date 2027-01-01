//! The table of fixtures. Every path in a rule contains the fixture's name,
//! so the rules of one fixture never touch another.
use super::{
    Answer::{self, Allow, Block, Replace, Rewrite},
    Fixture, Part, Request,
    Role::{self, Ads, Frame, Page, Shop, Switch},
};
use mellow_blocking::Kind;

/// Loads from the third party without filtering and is blocked with it.
const fn blocked(name: &'static str, kind: Kind, file: &'static str) -> Part {
    request(name, kind, Ads, file, Block, "loaded", "blocked")
}

/// Always loads. It shows that the kind works and isn't blocked too broadly.
const fn allowed(name: &'static str, kind: Kind, file: &'static str) -> Part {
    request(name, kind, Ads, file, Allow, "loaded", "loaded")
}

const fn request(
    name: &'static str,
    kind: Kind,
    role: Role,
    file: &'static str,
    answer: Answer,
    off: &'static str,
    on: &'static str,
) -> Part {
    let request = Some(Request {
        role,
        file,
        kind,
        source: None,
        answer,
    });
    Part {
        name,
        request,
        off,
        on,
    }
}

const fn from(mut part: Part, role: Role, file: &'static str) -> Part {
    if let Some(request) = &mut part.request {
        request.source = Some((role, file));
    }
    part
}

/// Something only the page can see.
const fn seen(name: &'static str, off: &'static str, on: &'static str) -> Part {
    Part {
        name,
        request: None,
        off,
        on,
    }
}

const BASE: Fixture = Fixture {
    name: "",
    role: Page,
    html: "",
    rules: "",
    trusted: "",
    stop: "",
    query: "",
    clicks: 0,
    holds: false,
    parts: &[],
};

pub fn fixture(name: &str) -> &'static Fixture {
    FIXTURES
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no fixture {name}"))
}

pub const FIXTURES: &[Fixture] = &[
    // One request of each kind, with a twin that must load.
    Fixture {
        name: "requests",
        html: include_str!("pages/requests.html"),
        rules: "||{ads}^*/requests/*/blocked.js|$script
||{ads}^*/requests/*/blocked.css|$stylesheet
||{ads}^*/requests/*/blocked.png|$image
||{ads}^*/requests/*/blocked.ttf|$font
||{ads}^*/requests/*/blocked.wav|$media
||{ads}^*/requests/*/blocked-fetch.json|$xmlhttprequest
||{ads}^*/requests/*/blocked-xhr.json|$xmlhttprequest
||{ads}^*/requests/*/blocked-ping|$ping
||{ads}^*/requests/*/blocked.svg|$object,image,subdocument,other
||{ads}^*/requests/*/blocked.html|$subdocument
||{ads}^*/requests/*/typed.json|$image",
        parts: &[
            blocked("script", Kind::Script, "blocked.js"),
            allowed("script-control", Kind::Script, "allowed.js"),
            blocked("style", Kind::Style, "blocked.css"),
            allowed("style-control", Kind::Style, "allowed.css"),
            blocked("image", Kind::Image, "blocked.png"),
            allowed("image-control", Kind::Image, "allowed.png"),
            blocked("font", Kind::Font, "blocked.ttf"),
            allowed("font-control", Kind::Font, "allowed.ttf"),
            blocked("media", Kind::Media, "blocked.wav"),
            allowed("media-control", Kind::Media, "allowed.wav"),
            blocked("fetch", Kind::Fetch, "blocked-fetch.json"),
            allowed("fetch-control", Kind::Fetch, "allowed-fetch.json"),
            blocked("xhr", Kind::Fetch, "blocked-xhr.json"),
            allowed("xhr-control", Kind::Fetch, "allowed-xhr.json"),
            // A page can't see what happens to a ping.
            request("ping", Kind::Ping, Ads, "blocked-ping", Block, "", ""),
            request(
                "ping-control",
                Kind::Ping,
                Ads,
                "allowed-ping",
                Allow,
                "",
                "",
            ),
            blocked("object", Kind::Object, "blocked.svg"),
            allowed("object-control", Kind::Object, "allowed.svg"),
            blocked("frame", Kind::Frame, "blocked.html"),
            allowed("frame-control", Kind::Frame, "allowed.html"),
            // Its rule is for images only, so the adapter must pass the kind.
            allowed("other-kind", Kind::Fetch, "typed.json"),
        ],
        ..BASE
    },
    // Two real link clicks, then a chain driven entirely by the page.
    Fixture {
        name: "navigation",
        html: include_str!("pages/navigation.html"),
        rules: "||{ads}^*/navigation/*/blocked-*.js|$script
{page}##.nav-home
{frame},{ads}##.nav-away
{page}##+js(set-constant, mellowNavHome, true)
{frame},{ads}##+js(set-constant, mellowNavAway, true)",
        clicks: 2,
        parts: &[
            blocked("same", Kind::Script, "blocked-same.js"),
            blocked("other", Kind::Script, "blocked-other.js"),
            blocked("post", Kind::Script, "blocked-post.js"),
            blocked("timer", Kind::Script, "blocked-timer.js"),
            blocked("redirect", Kind::Script, "blocked-redirect.js"),
            blocked("back", Kind::Script, "blocked-back.js"),
            blocked("forward", Kind::Script, "blocked-forward.js"),
            blocked("meta", Kind::Script, "blocked-meta.js"),
            blocked("frame", Kind::Script, "blocked-frame.js"),
            allowed("control", Kind::Script, "allowed.js"),
            seen("scriptlets", "none", "first"),
            seen("css", "none", "first"),
            request(
                "first-hop",
                Kind::Document,
                Page,
                "hop-page-redirect.html",
                Allow,
                "",
                "",
            ),
            request(
                "second-hop",
                Kind::Document,
                Ads,
                "hop-ads-redirect.html",
                Allow,
                "",
                "",
            ),
            request(
                "frame-origin",
                Kind::Frame,
                Page,
                "child.html",
                Allow,
                "",
                "",
            ),
            request(
                "frame-destination",
                Kind::Frame,
                Frame,
                "frame.html",
                Allow,
                "",
                "",
            ),
        ],
        ..BASE
    },
    // Only the last of three hops has a rule.
    Fixture {
        name: "redirect",
        html: include_str!("pages/redirect.html"),
        rules: "||{ads}^*/redirect/*/last.js|$script
||{ads}^*/redirect/*/last.html|$subdocument",
        parts: &[
            request(
                "first-hop",
                Kind::Script,
                Page,
                "hop-page-last.js",
                Allow,
                "",
                "",
            ),
            request(
                "second-hop",
                Kind::Script,
                Ads,
                "hop-ads-last.js",
                Allow,
                "",
                "",
            ),
            blocked("last-hop", Kind::Script, "last.js"),
            blocked("frame-last-hop", Kind::Frame, "last.html"),
            allowed("frame-control", Kind::Frame, "fine.html"),
            allowed("control", Kind::Script, "fine.js"),
        ],
        ..BASE
    },
    Fixture {
        name: "worker",
        html: include_str!("pages/worker.html"),
        rules: "||{ads}^*/worker/*/blocked.json|$xmlhttprequest
||{ads}^*/worker/*/blocked.js|$script,other",
        parts: &[
            blocked("fetch", Kind::Fetch, "blocked.json"),
            allowed("fetch-control", Kind::Fetch, "allowed.json"),
            blocked("import", Kind::Script, "blocked.js"),
            allowed("import-control", Kind::Script, "allowed.js"),
        ],
        ..BASE
    },
    Fixture {
        name: "service-worker",
        html: include_str!("pages/service-worker.html"),
        rules: "||{ads}^*/service-worker/*/blocked.json|$xmlhttprequest
||{ads}^*/service-worker/*/last.json|$xmlhttprequest",
        parts: &[
            blocked("fetch", Kind::Fetch, "blocked.json"),
            allowed("fetch-control", Kind::Fetch, "allowed.json"),
            blocked("redirect", Kind::Fetch, "last.json"),
        ],
        ..BASE
    },
    // Each frame asks for a script, has a hidden element and, if it has an
    // address, a scriptlet.
    Fixture {
        name: "frames",
        html: include_str!("pages/frames.html"),
        rules: "||{ads}^*/frames/*/cross.js|$script
||{ads}^*/frames/*/same.js|$script
||{ads}^*/frames/*/blank.js|$script
||{ads}^*/frames/*/srcdoc.js|$script
{page},{frame}##.mellow-frame-ad
{frame}##+js(set-constant, mellowFrame, true)",
        parts: &[
            from(
                blocked("cross", Kind::Script, "cross.js"),
                Frame,
                "cross.html",
            ),
            seen("cross-cosmetic", "visible", "hidden"),
            seen("cross-scriptlet", "never", "first"),
            from(blocked("same", Kind::Script, "same.js"), Page, "same.html"),
            seen("same-cosmetic", "visible", "hidden"),
            blocked("blank", Kind::Script, "blank.js"),
            seen("blank-cosmetic", "visible", "hidden"),
            blocked("srcdoc", Kind::Script, "srcdoc.js"),
            seen("srcdoc-cosmetic", "visible", "hidden"),
        ],
        ..BASE
    },
    // The first click opens the advert, the second one the ordinary page.
    Fixture {
        name: "popup",
        html: include_str!("pages/popup.html"),
        rules: "||{ads}^*/popup/*/blocked.html|$popup",
        clicks: 2,
        parts: &[
            seen("clicks", "2", "2"),
            request("popup", Kind::Popup, Ads, "blocked.html", Block, "", ""),
            request(
                "popup-control",
                Kind::Popup,
                Ads,
                "allowed.html",
                Allow,
                "",
                "",
            ),
        ],
        ..BASE
    },
    Fixture {
        name: "removeparam",
        html: include_str!("pages/removeparam.html"),
        rules: "||{page}^*/removeparam/$document,removeparam=mellow_click
||{ads}^*/removeparam/$xmlhttprequest,removeparam=mellow_click
@@||{ads}^*/removeparam/*/kept.json$xmlhttprequest,removeparam=mellow_click",
        query: "?keep=1&mellow_click=2",
        parts: &[
            request(
                "document",
                Kind::Document,
                Page,
                "?keep=1&mellow_click=2",
                Rewrite,
                "keep=1&mellow_click=2",
                "keep=1",
            ),
            request(
                "fetch",
                Kind::Fetch,
                Ads,
                "echo.json?keep=1&mellow_click=2",
                Rewrite,
                "keep=1&mellow_click=2",
                "keep=1",
            ),
            request(
                "exception",
                Kind::Fetch,
                Ads,
                "kept.json?keep=1&mellow_click=2",
                Allow,
                "keep=1&mellow_click=2",
                "keep=1&mellow_click=2",
            ),
        ],
        ..BASE
    },
    // The page must get the replacement, not an error.
    Fixture {
        name: "replacement",
        html: include_str!("pages/replacement.html"),
        rules: "||{ads}^*/replacement/*/library.js|$script,redirect=noop.js
||{ads}^*/replacement/*/advert.svg|$image,redirect=1x1.gif",
        parts: &[
            request(
                "script",
                Kind::Script,
                Ads,
                "library.js",
                Replace,
                "original",
                "replaced",
            ),
            request(
                "image",
                Kind::Image,
                Ads,
                "advert.svg",
                Replace,
                "original",
                "replaced",
            ),
        ],
        ..BASE
    },
    Fixture {
        name: "csp",
        html: include_str!("pages/csp.html"),
        rules: "||{page}^*/csp/$csp=img-src 'none'",
        parts: &[seen("policy", "loaded", "refused")],
        ..BASE
    },
    Fixture {
        name: "cosmetic",
        html: include_str!("pages/cosmetic.html"),
        rules: "{page}##.mellow-specific
{page}##.mellow-excepted
{page}#@#.mellow-excepted",
        parts: &[
            seen("specific", "visible", "hidden"),
            seen("exception", "visible", "visible"),
            seen("control", "visible", "visible"),
        ],
        ..BASE
    },
    // These rules name no site. The adapter must report names it finds.
    Fixture {
        name: "generic",
        html: include_str!("pages/generic.html"),
        rules: "##.mellow-generic-class
###mellow-generic-id
##.mellow-generic-later
##.mellow-generic-excepted
{page}#@#.mellow-generic-excepted",
        parts: &[
            seen("class", "visible", "hidden"),
            seen("id", "visible", "hidden"),
            // Added long after the page has loaded.
            seen("later", "visible", "hidden"),
            seen("exception", "visible", "visible"),
        ],
        ..BASE
    },
    Fixture {
        name: "procedural",
        html: include_str!("pages/procedural.html"),
        rules: "{page}##.mellow-card:has-text(Sponsored)",
        parts: &[
            seen("match", "visible", "hidden"),
            seen("later", "visible", "hidden"),
            seen("control", "visible", "visible"),
        ],
        ..BASE
    },
    // `late` means the scriptlet ran, but after the page's own code.
    Fixture {
        name: "scriptlet",
        html: include_str!("pages/scriptlet.html"),
        rules: "{page}##+js(set-constant, mellowScriptlet, true)",
        parts: &[seen("order", "never", "first")],
        ..BASE
    },
    // The same rule in a standard and in a trusted list.
    Fixture {
        name: "trust",
        html: include_str!("pages/trust.html"),
        rules: "{page}##+js(trusted-set-constant, mellowStandardList, true)",
        trusted: "{page}##+js(trusted-set-constant, mellowTrustedList, true)",
        parts: &[
            seen("standard-list", "never", "never"),
            seen("trusted-list", "never", "first"),
        ],
        ..BASE
    },
    Fixture {
        name: "websocket",
        html: include_str!("pages/websocket.html"),
        rules: "||{ads}^*/websocket/*/blocked-socket|$websocket",
        parts: &[
            blocked("socket", Kind::WebSocket, "blocked-socket"),
            allowed("control", Kind::WebSocket, "allowed-socket"),
        ],
        ..BASE
    },
    // With the switch on these behave like any page. With it off, expect the
    // result without filtering, also inside the frame from another site.
    Fixture {
        name: "switch",
        role: Switch,
        html: include_str!("pages/switch.html"),
        rules: "||{ads}^*/switch/*/page.js|$script
||{ads}^*/switch/*/frame.js|$script
{switch}##.mellow-switched
{switch}##+js(set-constant, mellowSwitched, true)",
        parts: SWITCH,
        ..BASE
    },
    Fixture {
        name: "switch-subdomain",
        role: Shop,
        html: include_str!("pages/switch.html"),
        rules: "||{ads}^*/switch-subdomain/*/page.js|$script
||{ads}^*/switch-subdomain/*/frame.js|$script",
        parts: SWITCH,
        ..BASE
    },
    // Load `Lists::new`, open this, wait for `Site::holding`, apply
    // `Lists::updated`, then release. The document keeps its old rules.
    Fixture {
        name: "update",
        html: include_str!("pages/update.html"),
        rules: "||{ads}^*/update/*/before.js|$script
||{ads}^*/update-next/*/before.js|$script",
        holds: true,
        parts: &[
            blocked("before", Kind::Script, "before.js"),
            allowed("after", Kind::Script, "after.js"),
        ],
        ..BASE
    },
    // The next document after the update.
    Fixture {
        name: "update-next",
        html: include_str!("pages/update.html"),
        parts: &[
            allowed("before", Kind::Script, "before.js"),
            blocked("after", Kind::Script, "after.js"),
        ],
        ..BASE
    },
    // Nothing may reach the server, not even a connection for this host. Only
    // a rule for a whole host, or one with $document, can stop a page.
    Fixture {
        name: "stop",
        role: Role::Stop,
        html: include_str!("pages/plain.html"),
        stop: "||{stop}^*/stop/$document",
        parts: &[request(
            "page",
            Kind::Document,
            Role::Stop,
            "",
            Answer::Stop,
            "loaded",
            "",
        )],
        ..BASE
    },
    // An ordinary list never refuses a page that the owner opens.
    Fixture {
        name: "document",
        html: include_str!("pages/plain.html"),
        rules: "||{page}^*/document/*/|",
        parts: &[request(
            "page",
            Kind::Document,
            Page,
            "",
            Allow,
            "loaded",
            "loaded",
        )],
        ..BASE
    },
];

const SWITCH: &[Part] = &[
    blocked("request", Kind::Script, "page.js"),
    from(
        blocked("frame", Kind::Script, "frame.js"),
        Frame,
        "inner.html",
    ),
    seen("cosmetic", "visible", "hidden"),
    seen("scriptlet", "never", "first"),
];
