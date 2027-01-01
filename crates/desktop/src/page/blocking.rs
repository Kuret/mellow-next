//! What the blocker did on the page on screen. Counts and hosts stay in
//! memory and go away with the document. Nothing here is saved or synced.
use super::*;
use mellow_surface::{Hit, Kind};

/// The most rows that the shield lists for one document.
pub const MAX_ROWS: usize = 100;
/// A helper answers a new set of rules well within this time.
const CONFIRM: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Row {
    pub host: String,
    pub kind: Kind,
    pub count: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SiteScope {
    Domain,
    ExactHost,
}

/// A stand-in for `mellow_surface::Capabilities` until it reaches this branch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Capabilities {
    pub websockets: bool,
    pub redirects: bool,
    pub removeparam: bool,
    pub procedural: bool,
    pub scriptlets: bool,
    pub csp: bool,
    pub counts: bool,
    pub site_scope: SiteScope,
}

/// The table in the design. `mellow_host::capabilities` replaces it.
pub fn capabilities(engine: &str) -> Capabilities {
    let all = Capabilities {
        websockets: true,
        redirects: true,
        removeparam: true,
        procedural: true,
        scriptlets: true,
        csp: true,
        counts: true,
        site_scope: SiteScope::Domain,
    };
    match engine {
        "Chromium" => Capabilities {
            websockets: false,
            csp: false,
            ..all
        },
        "WebKit" => Capabilities {
            redirects: false,
            removeparam: false,
            csp: false,
            counts: false,
            ..all
        },
        "Ladybird" => Capabilities {
            procedural: false,
            scriptlets: false,
            counts: false,
            site_scope: SiteScope::ExactHost,
            ..all
        },
        _ => all,
    }
}

fn join(parts: &[&str]) -> String {
    match parts {
        [] => String::new(),
        [one] => (*one).into(),
        [first @ .., last] => format!("{} or {last}", first.join(", ")),
    }
}

impl Capabilities {
    /// One line for the owner. It names only what this engine leaves out.
    pub fn limits(self, engine: &str) -> String {
        let missing: Vec<_> = [
            (self.websockets, "block WebSocket connections"),
            (self.redirects, "replace blocked files"),
            (self.removeparam, "remove tracking from addresses"),
            (
                self.procedural && self.scriptlets,
                "run a list’s advanced page rules",
            ),
            (self.csp, "apply a list’s security policies"),
            (self.counts, "count what it blocks"),
        ]
        .into_iter()
        .filter_map(|(works, what)| (!works).then_some(what))
        .collect();
        let mut line = if missing.is_empty() {
            format!("{engine} supports every rule type that Mellow Next uses.")
        } else {
            format!("{engine} can’t {}.", join(&missing))
        };
        // The list engine of WebKitGTK hears about a page while it is asked for.
        if engine == "WebKit" && cfg!(target_os = "linux") {
            line.push_str(" A dangerous page can receive one request before it is stopped, but it’s never shown.");
        }
        if self.site_scope == SiteScope::ExactHost {
            line.push_str(
                " After you turn blocking off, another part of the site may need a reload.",
            );
        }
        line
    }
}

#[derive(Default)]
pub struct Blocking {
    /// What the current document reported. None until the first report.
    pub enabled: Option<bool>,
    pub blocked: u32,
    rows: Vec<Row>,
    /// The address of a malicious page that was not opened.
    pub stopped: Option<String>,
    /// The helper had no usable rules and opened nothing.
    pub unusable: bool,
    /// This view runs without any rules, after a confirmation.
    pub unfiltered: bool,
    /// The newest rules this view confirmed, and the ones to reload for.
    applied: u64,
    waiting: Option<(u64, Instant)>,
}

impl Blocking {
    /// A new document starts at zero. How the view itself runs stays. The
    /// loading indicator is no sign of one: a frame can turn it on as well.
    pub(super) fn begin(&mut self) {
        self.enabled = None;
        self.blocked = 0;
        self.rows.clear();
    }

    /// Counts are totals of one document, so a later report replaces a row.
    pub(super) fn report(&mut self, enabled: bool, blocked: u32, recent: Vec<Hit>) {
        self.enabled = Some(enabled);
        self.blocked = blocked;
        for hit in recent {
            if let Some(row) = self
                .rows
                .iter_mut()
                .find(|row| row.kind == hit.kind && row.host == hit.host)
            {
                row.count = hit.count;
            } else if self.rows.len() < MAX_ROWS {
                self.rows.push(Row {
                    host: hit.host,
                    kind: hit.kind,
                    count: hit.count,
                });
            }
        }
    }

    /// One more row, for the pictures of the screens.
    #[doc(hidden)]
    pub fn sample(&mut self, host: &str, kind: Kind, count: u32) {
        let hit = Hit {
            host: host.into(),
            kind,
            count,
        };
        self.report(true, self.blocked + count, vec![hit]);
    }

    /// A report that arrived while the session or another engine was busy.
    pub(super) fn merge(&mut self, later: Blocking) {
        if later.enabled.is_none() {
            return;
        }
        self.enabled = later.enabled;
        self.blocked = later.blocked;
        for row in later.rows {
            if let Some(old) = self
                .rows
                .iter_mut()
                .find(|old| old.kind == row.kind && old.host == row.host)
            {
                old.count = row.count;
            } else if self.rows.len() < MAX_ROWS {
                self.rows.push(row);
            }
        }
    }

    /// The busiest hosts first. The order holds still between equal counts.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = self.rows.clone();
        rows.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| a.host.cmp(&b.host))
                .then_with(|| a.kind.cmp(&b.kind))
        });
        rows
    }

    /// Wait for the rules that were just sent. True if the view has them.
    pub fn expect_rules(&mut self, generation: u64) -> bool {
        let ready = self.applied >= generation;
        self.waiting = (!ready).then(|| (generation, Instant::now()));
        ready
    }

    /// Whether these are the rules that the owner is waiting for.
    pub(super) fn confirm(&mut self, generation: u64) -> bool {
        self.applied = self.applied.max(generation);
        let ready = self
            .waiting
            .is_some_and(|(wanted, _)| self.applied >= wanted);
        if ready {
            self.waiting = None;
        }
        ready
    }

    pub(super) fn overdue(&mut self, now: Instant) -> bool {
        let late = self
            .waiting
            .is_some_and(|(_, since)| now.saturating_duration_since(since) > CONFIRM);
        if late {
            self.waiting = None;
        }
        late
    }
}

pub fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Document => "Page",
        Kind::Frame => "Frame",
        Kind::Script => "Script",
        Kind::Style => "Style sheet",
        Kind::Image => "Image",
        Kind::Font => "Font",
        Kind::Media => "Media",
        Kind::Fetch => "Background request",
        Kind::Object => "Plug-in content",
        Kind::Ping => "Ping",
        Kind::Popup => "Pop-up",
        Kind::WebSocket => "WebSocket",
        Kind::Other => "Other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(host: &str, kind: Kind, count: u32) -> Hit {
        Hit {
            host: host.into(),
            kind,
            count,
        }
    }

    #[test]
    fn later_reports_replace_counts_and_a_new_document_starts_at_zero() {
        let mut page = Blocking::default();
        page.report(true, 4, vec![hit("ads.test", Kind::Script, 4)]);
        page.report(
            true,
            9,
            vec![
                hit("ads.test", Kind::Script, 6),
                hit("ads.test", Kind::Image, 3),
            ],
        );
        assert_eq!(page.blocked, 9);
        let rows = page.rows();
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].kind, rows[0].count), (Kind::Script, 6));
        page.begin();
        assert_eq!((page.blocked, page.enabled), (0, None));
        assert!(page.rows().is_empty());
    }

    #[test]
    fn a_page_never_keeps_more_than_a_hundred_rows() {
        let mut page = Blocking::default();
        for batch in 0..30 {
            let hits = (0..20)
                .map(|n| hit(&format!("h{batch}-{n}.test"), Kind::Image, 1))
                .collect();
            page.report(true, batch * 20 + 20, hits);
        }
        assert_eq!(page.rows().len(), MAX_ROWS);
        assert_eq!(page.blocked, 600);
        // A known host still counts on.
        page.report(true, 700, vec![hit("h0-0.test", Kind::Image, 101)]);
        assert_eq!(page.rows()[0].count, 101);
    }

    #[test]
    fn only_the_reply_to_a_change_reloads_the_page() {
        let mut page = Blocking::default();
        assert!(!page.confirm(3));
        assert!(!page.expect_rules(5));
        assert!(!page.overdue(Instant::now()));
        // An earlier change can still be on its way.
        assert!(!page.confirm(4));
        assert!(page.confirm(5) && !page.confirm(6));
        assert!(page.expect_rules(6));
        assert!(!page.expect_rules(7));
        assert!(page.overdue(Instant::now() + CONFIRM * 2));
        assert!(!page.confirm(7));
    }

    #[test]
    fn every_engine_names_its_own_limits() {
        let line = |engine| capabilities(engine).limits(engine);
        assert_eq!(
            line("Chromium"),
            "Chromium can’t block WebSocket connections or apply a list’s security policies."
        );
        assert_eq!(
            line("Gecko"),
            "Gecko supports every rule type that Mellow Next uses."
        );
        assert!(line("WebKit").starts_with(
            "WebKit can’t replace blocked files, remove tracking from addresses, apply a list’s security policies or count what it blocks."
        ));
        assert_eq!(
            line("WebKit").contains("one request"),
            cfg!(target_os = "linux")
        );
        assert_eq!(
            line("Ladybird"),
            "Ladybird can’t run a list’s advanced page rules or count what it blocks. After you turn blocking off, another part of the site may need a reload."
        );
    }
}
