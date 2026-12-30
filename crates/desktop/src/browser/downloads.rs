//! Temporary download history is scoped exactly like the tab sessions.
//! No destination, suggested name or authorization enters the shared model.
use super::*;
use mellow_desktop::page::{Download, Publication};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Files {
    saving: Vec<Publication>,
    recent: Vec<Receipt>,
}

struct Receipt {
    ticket: u64,
    name: String,
    origin: String,
    bytes: u64,
    result: Result<PathBuf, String>,
}

impl Files {
    pub(super) fn pending(&self) -> bool {
        !self.saving.is_empty()
    }

    pub(super) fn saving(&mut self, job: Publication) {
        self.saving.push(job);
    }

    pub(super) fn forget(&mut self) {
        self.recent.clear();
    }

    pub(super) fn poll(&mut self) -> Option<String> {
        let mut last = None;
        self.saving.retain(|job| {
            let Some(result) = job.poll() else {
                return true;
            };
            let name = result
                .as_ref()
                .ok()
                .and_then(|path| path.file_name())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| job.file.name.clone());
            last = Some(match &result {
                Ok(_) => format!("Saved {name}"),
                Err(reason) => reason.clone(),
            });
            self.recent.insert(
                0,
                Receipt {
                    ticket: job.file.ticket,
                    name,
                    origin: job.file.origin.clone(),
                    bytes: job.file.received,
                    result,
                },
            );
            self.recent.truncate(20);
            false
        });
        last
    }
}

pub(super) fn size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MiB", bytes as f64 / 1_048_576.)
    }
}

fn progress(file: &Download) -> String {
    let total = file.bytes.map(size);
    if file.offered() {
        total.unwrap_or_else(|| "Size unknown".into())
    } else if let Some(total) = total {
        format!("{} of {total}", size(file.received))
    } else {
        format!("{} received", size(file.received))
    }
}

const GONE: &str = "This download is no longer available.";

/// What a folder from the native picker still applies to. The picker stays
/// open while sync, the page and the lock carry on underneath it.
#[derive(Debug, PartialEq)]
enum Chosen {
    Accept,
    /// The tab closed or moved elsewhere, or the offer expired.
    Gone,
    Ignore,
}

/// `offer` is the live download with this ticket and whether it still waits
/// for a destination. `kept` means its bytes are being saved or are listed.
/// A confirmed destination is final. Nothing is said about files once the
/// session that offered them is locked or replaced.
fn chosen(offer: Option<bool>, kept: bool, quiet: bool) -> Chosen {
    match offer {
        Some(true) => Chosen::Accept,
        None if !kept && !quiet => Chosen::Gone,
        _ => Chosen::Ignore,
    }
}

#[derive(Clone, Debug)]
pub(super) enum Action {
    Save(u64),
    Choose(u64),
    Cancel(u64),
    Reveal(u64),
    Clear,
}

impl Browser {
    fn downloads(&self) -> impl Iterator<Item = &Download> {
        self.pages.values().filter_map(|p| p.download.as_ref())
    }

    fn offered_file(&self) -> Option<&Download> {
        self.downloads()
            .filter(|v| v.offered())
            .max_by_key(|v| v.ticket)
    }

    pub(super) fn download_panel(&self) -> Panel {
        match self.offered_file() {
            Some(file) => Panel::File(file.ticket),
            None => Panel::Downloads,
        }
    }

    pub(super) fn file_menu(&self) -> Vec<Entry> {
        let mut active = self.downloads().collect::<Vec<_>>();
        active.sort_by_key(|v| std::cmp::Reverse((v.offered(), v.ticket)));
        let mut entries: Vec<_> = active
            .into_iter()
            .map(|file| {
                Entry::new(
                    "download",
                    file.name.clone(),
                    Op::Menu(Panel::File(file.ticket)),
                )
                .hint(if file.offered() {
                    "Review".to_owned()
                } else {
                    progress(file)
                })
            })
            .collect();
        entries.extend(self.files.saving.iter().map(|job| {
            Entry::new(
                "loader-circle",
                job.file.name.clone(),
                Op::Menu(Panel::File(job.file.ticket)),
            )
            .hint("Saving")
        }));
        for (i, saved) in self.files.recent.iter().enumerate() {
            let mut item = Entry::new(
                if saved.result.is_ok() { "check" } else { "x" },
                saved.name.clone(),
                Op::Menu(Panel::File(saved.ticket)),
            )
            .hint(if saved.result.is_ok() {
                size(saved.bytes)
            } else {
                "Failed".to_owned()
            });
            item.line = i == 0 && !entries.is_empty();
            entries.push(item);
        }
        if !self.files.recent.is_empty() {
            entries.push(Entry::new("trash-2", "Clear list", Op::Download(Action::Clear)).gap());
        }
        entries
    }

    pub(super) fn file_actions(&self, ticket: u64) -> Vec<Entry> {
        let mut entries = vec![];
        if let Some(file) = self.downloads().find(|f| f.ticket == ticket) {
            if file.offered() {
                entries.push(Entry::new(
                    "download",
                    "Save to Downloads",
                    Op::Download(Action::Save(ticket)),
                ));
                entries.push(Entry::new(
                    "folder-open",
                    "Choose folder…",
                    Op::Download(Action::Choose(ticket)),
                ));
            }
            entries.push(
                Entry::new("x", "Cancel download", Op::Download(Action::Cancel(ticket))).danger(),
            );
        } else if self
            .files
            .saving
            .iter()
            .any(|job| job.file.ticket == ticket)
        {
            entries.push(
                Entry::new("x", "Cancel save", Op::Download(Action::Cancel(ticket))).danger(),
            );
        } else if self
            .files
            .recent
            .iter()
            .any(|file| file.ticket == ticket && file.result.is_ok())
        {
            entries.push(Entry::new(
                "folder-open",
                "Show in folder",
                Op::Download(Action::Reveal(ticket)),
            ));
        }
        entries.push(Entry::new("history", "All downloads", Op::Menu(Panel::Downloads)).gap());
        entries
    }

    pub(super) fn file_header(&self, ticket: u64) -> (String, String) {
        if let Some(file) = self.downloads().find(|f| f.ticket == ticket) {
            let detail = if file.offered() {
                if self.core.is_isolated() {
                    "Saving writes the file outside this Space. Keep the tab open while downloading. Existing files won’t be replaced."
                } else {
                    "Keep the tab open while downloading. Existing files won’t be replaced."
                }
            } else {
                "Keep the tab open while downloading."
            };
            return (
                file.name.clone(),
                format!("{}\n{}\n\n{detail}", file.origin, progress(file)),
            );
        }
        if let Some(job) = self
            .files
            .saving
            .iter()
            .find(|job| job.file.ticket == ticket)
        {
            return (job.file.name.clone(), "Saving to this device…".into());
        }
        if let Some(file) = self.files.recent.iter().find(|f| f.ticket == ticket) {
            let detail = match &file.result {
                Ok(path) => path
                    .parent()
                    .map(|d| d.display().to_string())
                    .unwrap_or_default(),
                Err(error) => error.clone(),
            };
            return (
                file.name.clone(),
                format!("{}\n{}\n\n{detail}", file.origin, size(file.bytes)),
            );
        }
        (
            "Download unavailable".into(),
            "Open the link again to retry.".into(),
        )
    }

    pub(super) fn files_header(&self) -> (String, String) {
        let detail = if self.files.saving.is_empty()
            && self.downloads().next().is_none()
            && self.files.recent.is_empty()
        {
            "No downloads this session."
        } else {
            "Clearing this list keeps the files on your device."
        };
        ("Downloads".into(), detail.into())
    }

    fn files_held(&self) -> bool {
        self.preview.is_some()
            || self.sidebar.locked
            || self.core.is_protected()
            || self.gate.is_some()
            || self.importing
    }

    fn chosen_for(&self, ticket: u64, generation: u64) -> Chosen {
        if self.files_held() {
            return Chosen::Ignore;
        }
        let offer = self
            .downloads()
            .find(|file| file.ticket == ticket)
            .map(Download::offered);
        let kept = self
            .files
            .saving
            .iter()
            .map(|job| job.file.ticket)
            .chain(self.files.recent.iter().map(|file| file.ticket))
            .any(|known| known == ticket);
        // A lock, profile or partition change and a history clear each
        // start a new generation.
        chosen(offer, kept, generation != self.icon_generation)
    }

    fn accept_file(&mut self, ticket: u64, folder: Option<PathBuf>) {
        if self.files_held() {
            return;
        }
        if let Some(page) = self
            .pages
            .values_mut()
            .find(|p| p.download.as_ref().is_some_and(|d| d.ticket == ticket))
            && !page.accept_download(ticket, folder)
        {
            self.tell(GONE);
        }
    }

    pub(super) fn download_action(&mut self, action: Action, cx: &mut Cx) {
        if self.core.is_protected() {
            return;
        }
        match action {
            Action::Save(ticket) => self.accept_file(ticket, None),
            Action::Choose(ticket) => {
                if !self
                    .downloads()
                    .any(|file| file.ticket == ticket && file.offered())
                {
                    return;
                }
                let choose = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some("Save here".into()),
                });
                let generation = self.icon_generation;
                cx.spawn(async move |entity, cx| {
                    let selected = choose.await;
                    let _ = entity.update(cx, |this, cx| {
                        match this.chosen_for(ticket, generation) {
                            Chosen::Accept => match selected {
                                Ok(Ok(Some(mut items))) => {
                                    if let Some(path) = items.pop() {
                                        this.accept_file(ticket, Some(path));
                                    }
                                }
                                Ok(Ok(None)) => {}
                                _ => this.tell("Couldn’t open the folder picker."),
                            },
                            // Only a folder that was really chosen went nowhere.
                            Chosen::Gone
                                if matches!(&selected, Ok(Ok(Some(items))) if !items.is_empty()) =>
                            {
                                this.tell(GONE)
                            }
                            _ => return,
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Action::Cancel(ticket) => {
                for page in self.pages.values_mut() {
                    page.cancel_download(ticket);
                }
                for job in &self.files.saving {
                    if job.file.ticket == ticket {
                        job.cancel();
                    }
                }
            }
            Action::Reveal(ticket) => {
                if let Some(path) = self
                    .files
                    .recent
                    .iter()
                    .find(|f| f.ticket == ticket)
                    .and_then(|f| f.result.as_ref().ok())
                {
                    if path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                        cx.reveal_path(path);
                    } else {
                        self.tell("This file is no longer in the folder where it was saved.");
                    }
                }
            }
            Action::Clear => self.files.forget(),
        }
    }

    pub(super) fn attachment_view(&self, id: &str, ticket: u64, cx: &mut Cx) -> Div {
        // A direct attachment URL never commits a document. Keep the source
        // page intact when the download originated in an existing document.
        let p = self.theme;
        let (glyph, title, note, action, op) =
            if let Some(file) = self.downloads().find(|f| f.ticket == ticket) {
                (
                    "download",
                    file.name.clone(),
                    format!("{} · {}", file.origin, progress(file)),
                    if file.offered() {
                        "Review download"
                    } else {
                        "View download"
                    },
                    Op::Menu(Panel::File(ticket)),
                )
            } else if let Some(job) = self.files.saving.iter().find(|j| j.file.ticket == ticket) {
                (
                    "download",
                    job.file.name.clone(),
                    "Saving to this device…".into(),
                    "View download",
                    Op::Menu(Panel::File(ticket)),
                )
            } else if let Some(file) = self.files.recent.iter().find(|f| f.ticket == ticket) {
                match &file.result {
                    Ok(_) => (
                        "check",
                        file.name.clone(),
                        format!("Saved · {}", size(file.bytes)),
                        "Show in folder",
                        Op::Download(Action::Reveal(ticket)),
                    ),
                    Err(reason) => (
                        "x",
                        file.name.clone(),
                        reason.clone(),
                        "Try again",
                        Op::Retry(id.to_owned()),
                    ),
                }
            } else {
                (
                    "download",
                    "Download link".to_owned(),
                    self.row(id).map(|r| r.host.clone()).unwrap_or_default(),
                    "Request file again",
                    Op::Retry(id.to_owned()),
                )
            };
        vbox()
            .size_full()
            .justify_center()
            .items_center()
            .text_color(p.sub)
            .gap(px(10.))
            .child(
                center()
                    .size(px(54.))
                    .rounded_full()
                    .bg(p.hover)
                    .mb(px(7.))
                    .child(icon(glyph, 24.).text_color(p.accent)),
            )
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.ink)
                    .max_w(relative(0.9))
                    .truncate()
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_center()
                    .max_w(relative(0.88))
                    .child(note),
            )
            .child(
                center()
                    .id("review-file")
                    .role(Role::Button)
                    .aria_label(action)
                    .px(px(18.))
                    .h(px(36.))
                    .mt(px(12.))
                    .rounded(px(9.))
                    .bg(p.active)
                    .text_color(p.ink)
                    .border_1()
                    .border_color(p.line)
                    .hover(|s| s.bg(p.hover))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .child(action)
                    .on_click(cx.listener(move |this, _, w, cx| this.run(op.clone(), w, cx))),
            )
    }

    pub(super) fn download_card(&self, cx: &mut Cx) -> Option<AnyElement> {
        let file = self
            .offered_file()
            .or_else(|| self.downloads().max_by_key(|v| v.ticket))
            .or_else(|| self.files.saving.last().map(|job| &job.file))?;
        let p = self.theme;
        let ticket = file.ticket;
        let saving = self
            .files
            .saving
            .iter()
            .any(|job| job.file.ticket == ticket);
        let detail = if file.offered() {
            format!("Review · {}", progress(file))
        } else if saving {
            "Saving…".to_owned()
        } else {
            progress(file)
        };
        let fraction = file
            .bytes
            .filter(|v| *v != 0 && !file.offered())
            .map(|v| (file.received as f32 / v as f32).min(1.));
        let content = hbox()
            .gap(px(9.))
            .w_full()
            .h(px(48.))
            .px(px(9.))
            .child(icon("download", 16.).text_color(p.accent))
            .child(
                vbox()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .child(file.name.clone()),
                    )
                    .child(caption(detail.clone(), p.sub).truncate()),
            )
            .child(icon("chevron-right", 13.).text_color(p.quiet));
        Some(
            vbox()
                .flex_none()
                .id("live-download")
                .rounded(px(9.))
                .mb(px(6.))
                .bg(p.field)
                .hover(|s| s.bg(p.active))
                .overflow_hidden()
                .role(Role::Button)
                .aria_label(format!("{} · {detail}", file.name))
                .cursor_pointer()
                .child(content)
                .when_some(fraction, |el, value| {
                    el.child(div().h(px(2.)).w(relative(value)).bg(p.accent))
                })
                .on_click(
                    cx.listener(move |this, _, w, cx| {
                        this.run(Op::Menu(Panel::File(ticket)), w, cx)
                    }),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Chosen, chosen};

    #[test]
    fn a_folder_chosen_after_the_offer_vanished_is_reported_not_saved() {
        // Still waiting for a destination: the only state that may save.
        assert_eq!(chosen(Some(true), false, false), Chosen::Accept);
        // Another device closed or moved the tab, or the offer expired.
        assert_eq!(chosen(None, false, false), Chosen::Gone);
    }

    #[test]
    fn a_late_folder_never_replaces_a_confirmed_destination() {
        // Downloading, saving or finished: confirmed while the picker was open.
        for (offer, kept) in [(Some(false), false), (None, true), (Some(false), true)] {
            assert_eq!(chosen(offer, kept, false), Chosen::Ignore);
        }
    }

    #[test]
    fn a_late_folder_says_nothing_after_a_lock_or_profile_change() {
        for (offer, kept) in [(None, false), (None, true), (Some(false), false)] {
            assert_eq!(chosen(offer, kept, true), Chosen::Ignore);
        }
    }

    #[test]
    fn download_sizes_show_byte_counts_without_rounding_down_small_files() {
        for (count, label) in [
            (0, "0 B"),
            (95, "95 B"),
            (1024, "1.0 KiB"),
            (1572864, "1.5 MiB"),
            (536870912, "512.0 MiB"),
        ] {
            assert_eq!(super::size(count), label);
        }
    }
}
