//! Visits for Finder, the History menu and history search. The full history
//! can be long, so a worker reads it and drawing only sees the last answer.
use super::*;
use mellow_session::{HistoryPage, HistoryVisit, Recent};

/// Every row is laid out, so an older page replaces the one on screen.
const PAGE: u32 = 80;
const MENU: u32 = 30;
/// Finder has seven rows. Its six tab matches can each hide one address.
const SUGGESTIONS: u32 = 13;
/// A sync batch can add visits continuously. Follow it at a readable pace.
const REFRESH: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq)]
enum Want {
    Suggest { query: String, limit: u32 },
    Search { query: String, before: String },
}

pub(super) struct Found {
    want: Want,
    revision: u64,
    recent: Vec<Recent>,
    visits: Vec<HistoryVisit>,
    next: String,
}

impl Found {
    fn read(core: &Session, want: Want, revision: u64) -> Self {
        let (mut recent, mut visits, mut older) = (vec![], vec![], String::new());
        match &want {
            Want::Suggest { query, limit } => {
                recent = core.history_suggestions(query.clone(), *limit);
            }
            Want::Search { query, before } => {
                let HistoryPage { entries, next } =
                    core.history_page(query.clone(), before.clone(), PAGE);
                visits = entries;
                older = next;
            }
        }
        Self {
            want,
            revision,
            recent,
            visits,
            next: older,
        }
    }
}

/// The match the session uses. Until the answer to new text arrives, this
/// keeps the earlier rows that still fit instead of emptying the list.
fn fits(query: &str, title: &str, url: &str, host: &str) -> bool {
    let text = format!("{title}\n{url}\n{host}").to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

/// Visits from before timestamps were kept have none to show.
fn when(ms: i64, now: &jiff::Zoned) -> String {
    if ms <= 0 {
        return String::new();
    }
    let Ok(at) = jiff::Timestamp::from_millisecond(ms) else {
        return String::new();
    };
    let at = at.to_zoned(now.time_zone().clone());
    let (day, today) = (at.date(), now.date());
    let format = if day == today {
        "Today, %H:%M"
    } else if today.yesterday().is_ok_and(|yesterday| yesterday == day) {
        "Yesterday, %H:%M"
    } else if day.year() == today.year() {
        "%-d %b, %H:%M"
    } else {
        "%-d %b %Y, %H:%M"
    };
    at.strftime(format).to_string()
}

#[derive(Default)]
pub(super) struct Visits {
    found: Option<Found>,
    /// The cursors that led to this page. Empty on the newest one.
    trail: Vec<String>,
    /// One read at a time. Text typed meanwhile is read once, afterwards.
    job: Option<u64>,
    ticket: u64,
    started: Option<Instant>,
}

impl Visits {
    /// Forget everything on screen. A read in progress no longer counts.
    pub fn reset(&mut self) {
        *self = Self {
            ticket: self.ticket,
            ..Self::default()
        };
    }

    /// New text starts at the newest visit again.
    pub fn edited(&mut self) {
        if !self.trail.is_empty() {
            self.reset();
        }
    }

    fn search(&self, query: &str) -> Want {
        Want::Search {
            query: query.into(),
            before: self.trail.last().cloned().unwrap_or_default(),
        }
    }

    fn begin(&mut self, want: &Want, revision: u64, now: Instant) -> Option<u64> {
        if self.job.is_some() {
            return None;
        }
        if let Some(found) = self.found.as_ref().filter(|found| found.want == *want)
            && (found.revision == revision
                || self
                    .started
                    .is_some_and(|at| now.duration_since(at) < REFRESH))
        {
            return None;
        }
        self.ticket += 1;
        self.started = Some(now);
        self.job = Some(self.ticket);
        self.job
    }

    /// Returns whether this turned a page, or nothing for an outdated read.
    fn land(&mut self, ticket: u64, found: Found) -> Option<bool> {
        if self.job != Some(ticket) {
            return None;
        }
        self.job = None;
        let turned = matches!(
            (self.found.as_ref().map(|old| &old.want), &found.want),
            (
                Some(Want::Search { query: a, before: from }),
                Want::Search { query: b, before: to },
            ) if a == b && from != to
        );
        self.found = Some(found);
        Some(turned)
    }

    /// Only the page on screen can be turned. A second press waits for it.
    fn turn(&mut self, query: &str, older: Option<String>) -> bool {
        let Some(found) = &self.found else {
            return false;
        };
        if found.want != self.search(query) {
            return false;
        }
        match older {
            Some(cursor) => {
                let known = !cursor.is_empty() && cursor == found.next;
                if known {
                    self.trail.push(cursor);
                }
                known
            }
            None => self.trail.pop().is_some(),
        }
    }

    pub fn suggestions<'a>(&'a self, query: &'a str) -> impl Iterator<Item = &'a Recent> {
        self.found.iter().flat_map(move |found| {
            let exact = matches!(&found.want, Want::Suggest { query: asked, .. } if asked == query);
            found
                .recent
                .iter()
                .filter(move |page| exact || fits(query, &page.title, &page.url, &page.host))
        })
    }

    pub fn rows(&self, query: &str, now: &jiff::Zoned) -> Vec<Entry> {
        let Some(found) = &self.found else {
            return vec![];
        };
        let Want::Search {
            query: asked,
            before,
        } = &found.want
        else {
            return vec![];
        };
        let exact = asked == query;
        let mut rows = vec![];
        if exact && !before.is_empty() {
            rows.push(Entry::new("arrow-up", "Newer visits", Op::TurnVisits(None)));
        }
        rows.extend(
            found
                .visits
                .iter()
                .filter(|visit| exact || fits(query, &visit.title, &visit.url, &visit.host))
                .map(|visit| {
                    Entry::new("history", &visit.title, Op::Visit(visit.url.clone(), false))
                        .note(&visit.host)
                        .hint(when(visit.visited_ms, now))
                }),
        );
        if exact && !found.next.is_empty() {
            rows.push(Entry::new(
                "arrow-down",
                "Older visits",
                Op::TurnVisits(Some(found.next.clone())),
            ));
        }
        rows
    }

    /// What a search without rows says.
    pub fn status(&self, query: &str) -> &'static str {
        let done = self
            .found
            .as_ref()
            .is_some_and(|found| found.want == self.search(query));
        match (done, query.is_empty()) {
            (false, _) => "Searching…",
            (true, true) => "No visits yet.",
            (true, false) => "No matching visits.",
        }
    }
}

impl Browser {
    /// Nothing read before a lock may be drawn after it.
    pub(super) fn shown_visits(&self) -> Option<&Visits> {
        (!self.sidebar.locked && !self.core.is_locked()).then_some(&self.visits)
    }

    /// Clearing and recording reach other devices only from a synced
    /// profile's ordinary Spaces.
    pub(super) fn syncs_visits(&self) -> bool {
        self.sidebar.paired && !self.core.is_isolated()
    }

    fn wanted_visits(&self) -> Option<Want> {
        if self.preview.is_some() {
            return None;
        }
        self.shown_visits()?;
        if matches!(self.menu, Some((Panel::History, _))) {
            return Some(Want::Suggest {
                query: String::new(),
                limit: MENU,
            });
        }
        let query = self.field.line.text().trim();
        match &self.editing {
            Some(Sheet::Go | Sheet::New) if !query.starts_with('>') => Some(Want::Suggest {
                query: query.into(),
                limit: SUGGESTIONS,
            }),
            Some(Sheet::History) => Some(self.visits.search(query)),
            _ => None,
        }
    }

    /// Runs on every tick. It starts a read only when the list on screen
    /// asks for something else or the history changed.
    pub(super) fn load_visits(&mut self, cx: &mut Cx) {
        let Some(want) = self.wanted_visits() else {
            self.visits.reset();
            return;
        };
        // Take the revision first. A visit saved during the read is then
        // picked up by the next one.
        let revision = self.core.history_revision();
        let Some(ticket) = self.visits.begin(&want, revision, Instant::now()) else {
            return;
        };
        let core = self.core.clone();
        cx.spawn(async move |entity, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { Found::read(&core, want, revision) })
                .await;
            let _ = entity.update(cx, |this, cx| this.show_visits(ticket, found, cx));
        })
        .detach();
    }

    fn show_visits(&mut self, ticket: u64, found: Found, cx: &mut Cx) {
        let Some(turned) = self.visits.land(ticket, found) else {
            return;
        };
        if self.editing.is_some() {
            let entries = self.choices();
            if turned {
                let first = entries
                    .iter()
                    .position(|entry| matches!(entry.op, Op::Visit(..)))
                    .unwrap_or(0);
                self.choice.land(&entries, first);
                self.choice_scroll.set_offset(Point::default());
                self.choice_scroll.scroll_to_item(first);
            } else if self.choice.unset() {
                // The list was empty when the text changed.
                self.choice.pick(&entries, 0);
            }
        }
        cx.notify();
        self.load_visits(cx);
    }

    pub(super) fn turn_visits(&mut self, older: Option<String>, cx: &mut Cx) {
        if !matches!(self.editing, Some(Sheet::History)) {
            return;
        }
        let query = self.field.line.text().trim().to_owned();
        if self.visits.turn(&query, older) {
            self.load_visits(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Found, HistoryVisit, Instant, REFRESH, Recent, SUGGESTIONS, Visits, Want, when};

    fn now() -> jiff::Zoned {
        "2026-03-01T12:00:00+00:00[UTC]".parse().unwrap()
    }
    fn visit(id: &str, title: &str, ms: i64) -> HistoryVisit {
        HistoryVisit {
            id: id.into(),
            title: title.into(),
            url: format!("https://docs.test/{title}"),
            host: "docs.test".into(),
            visited_ms: ms,
        }
    }
    fn page(want: &Want, revision: u64, visits: Vec<HistoryVisit>, next: &str) -> Found {
        Found {
            want: want.clone(),
            revision,
            recent: vec![],
            visits,
            next: next.into(),
        }
    }
    fn labels(visits: &Visits, query: &str) -> Vec<String> {
        visits
            .rows(query, &now())
            .into_iter()
            .map(|row| row.label)
            .collect()
    }

    #[test]
    fn a_visit_shows_its_local_day_and_an_undated_one_shows_none() {
        let at = |text: &str| {
            let time: jiff::Timestamp = text.parse().unwrap();
            when(time.as_millisecond(), &now())
        };
        assert_eq!(at("2026-03-01T09:05:00Z"), "Today, 09:05");
        assert_eq!(at("2026-02-28T23:59:00Z"), "Yesterday, 23:59");
        assert_eq!(at("2026-01-03T14:00:00Z"), "3 Jan, 14:00");
        assert_eq!(at("2025-12-31T14:00:00Z"), "31 Dec 2025, 14:00");
        assert_eq!(when(0, &now()), "");
        assert_eq!(when(i64::MAX, &now()), "");
    }

    #[test]
    fn typing_keeps_rows_that_still_fit_until_the_answer_arrives() {
        let mut visits = Visits::default();
        let start = Instant::now();
        assert_eq!(visits.status(""), "Searching…");
        let all = visits.search("");
        let ticket = visits.begin(&all, 1, start).unwrap();
        // Text typed during a read waits. It never starts a second one.
        let some = visits.search("DOCS.test al");
        assert_eq!(visits.begin(&some, 1, start), None);
        // A repeated visit is a row of its own.
        let list = vec![
            visit("3", "Alpha", 0),
            visit("2", "Beta", 0),
            visit("1", "Alpha", 0),
        ];
        assert_eq!(visits.land(ticket, page(&all, 1, list, "1")), Some(false));
        assert_eq!(
            labels(&visits, ""),
            ["Alpha", "Beta", "Alpha", "Older visits"]
        );
        // The cursor belongs to the earlier text.
        assert_eq!(labels(&visits, "DOCS.test al"), ["Alpha", "Alpha"]);
        assert!(!visits.turn("DOCS.test al", Some("1".into())));

        let ticket = visits.begin(&some, 1, start).unwrap();
        assert_eq!(visits.land(ticket, page(&some, 1, vec![], "")), Some(false));
        assert!(labels(&visits, "DOCS.test al").is_empty());
        assert_eq!(visits.status("DOCS.test al"), "No matching visits.");
    }

    #[test]
    fn a_page_turns_once_and_new_text_returns_to_the_newest_visits() {
        let mut visits = Visits::default();
        let start = Instant::now();
        let newest = visits.search("");
        let ticket = visits.begin(&newest, 1, start).unwrap();
        visits.land(ticket, page(&newest, 1, vec![visit("2", "New", 0)], "2"));

        assert!(!visits.turn("", None));
        assert!(!visits.turn("", Some("other".into())));
        assert!(visits.turn("", Some("2".into())));
        // The first page stays on screen, but its row works only once.
        assert_eq!(labels(&visits, ""), ["New", "Older visits"]);
        assert!(!visits.turn("", Some("2".into())));
        let older = visits.search("");
        let ticket = visits.begin(&older, 1, start).unwrap();
        let list = vec![visit("1", "Old", 0)];
        assert_eq!(visits.land(ticket, page(&older, 1, list, "")), Some(true));
        assert_eq!(labels(&visits, ""), ["Newer visits", "Old"]);

        assert!(visits.turn("", None));
        assert_eq!(visits.search(""), newest);
        visits.trail.push("2".into());
        visits.edited();
        assert!(labels(&visits, "").is_empty());
        assert_eq!(visits.search("new"), Visits::default().search("new"));
    }

    #[test]
    fn a_closed_list_ignores_its_read_and_an_open_one_follows_changes() {
        let mut visits = Visits::default();
        let start = Instant::now();
        let want = visits.search("");
        let ticket = visits.begin(&want, 1, start).unwrap();
        // A lock, another profile or Escape came first.
        visits.reset();
        let private = vec![visit("1", "Private", 0)];
        assert_eq!(visits.land(ticket, page(&want, 1, private, "")), None);
        assert!(labels(&visits, "").is_empty());

        let next = visits.begin(&want, 1, start).unwrap();
        assert_ne!(next, ticket);
        visits.land(next, page(&want, 1, vec![], ""));
        assert_eq!(visits.status(""), "No visits yet.");
        assert_eq!(visits.begin(&want, 1, start + REFRESH), None);
        assert_eq!(visits.begin(&want, 2, start), None);
        assert!(visits.begin(&want, 2, start + REFRESH).is_some());
    }

    #[test]
    fn suggestions_never_leave_a_row_that_stopped_matching() {
        let recent = |title: &str| Recent {
            title: title.into(),
            url: format!("https://docs.test/{title}"),
            host: "docs.test".into(),
        };
        let mut visits = Visits::default();
        let want = Want::Suggest {
            query: "a".into(),
            limit: SUGGESTIONS,
        };
        let ticket = visits.begin(&want, 1, Instant::now()).unwrap();
        let mut found = page(&want, 1, vec![], "");
        found.recent = vec![recent("Alpha"), recent("Beta")];
        visits.land(ticket, found);
        assert_eq!(visits.suggestions("a").count(), 2);
        let titles: Vec<_> = visits.suggestions("docs be").map(|r| &r.title).collect();
        assert_eq!(titles, ["Beta"]);
        // Suggestions never appear as visits.
        assert!(labels(&visits, "a").is_empty());
    }
}
