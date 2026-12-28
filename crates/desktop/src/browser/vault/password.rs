//! The password has its own input target. No password text reaches Finder,
//! the undo buffer, a layout run, a page, or a request for surrounding text.
use super::*;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use zeroize::Zeroizing;

const MAX_BYTES: usize = 4096;

pub(super) struct Password {
    target: std::sync::Weak<()>,
    ime: preedit::Composition,
    value: Zeroizing<String>,
    mark: Option<usize>,
    select_all: bool,
    pub error: Option<String>,
}

impl Default for Password {
    fn default() -> Self {
        Self {
            target: Default::default(),
            ime: Default::default(),
            value: Zeroizing::new(String::with_capacity(MAX_BYTES)),
            mark: None,
            select_all: false,
            error: None,
        }
    }
}

impl Password {
    pub fn bound(target: std::sync::Weak<()>, ime: preedit::Composition) -> Self {
        Self {
            target,
            ime,
            ..Self::default()
        }
    }

    pub fn take(&mut self) -> Zeroizing<String> {
        let empty = Self::bound(self.target.clone(), self.ime.clone());
        std::mem::replace(self, empty).value
    }

    pub fn composing(&self) -> bool {
        self.mark.is_some()
    }

    pub fn mask(&self) -> String {
        "•".repeat(self.value.graphemes(true).take(38).count())
    }

    pub fn selected(&self) -> bool {
        self.select_all
    }

    pub fn select(&mut self) {
        self.select_all = true;
        self.mark = None;
    }

    fn keep(&mut self, n: usize) {
        // Truncating a String leaves the removed bytes in its allocation.
        let mut next = Self::bound(self.target.clone(), self.ime.clone());
        next.value.push_str(&self.value[..n]);
        *self = next;
    }

    pub fn backspace(&mut self) {
        let start = if self.select_all {
            0
        } else {
            self.value
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i)
        };
        self.keep(start);
    }

    pub fn insert(&mut self, text: &str, composing: bool) {
        let n = if self.select_all {
            0
        } else {
            self.mark.unwrap_or(self.value.len())
        };
        if text.len() > MAX_BYTES - n || text.chars().any(char::is_control) {
            // Reject the whole input, never create a silently truncated password.
            *self = Self::bound(self.target.clone(), self.ime.clone());
            self.error = Some("Enter a single line of 15 to 256 characters.".into());
            return;
        }
        if n != self.value.len() {
            self.keep(n);
        }
        self.select_all = false;
        self.mark = composing.then_some(n);
        self.error = None;
        self.value.push_str(text);
    }
}

type ContextOf<'a> = Context<'a, Password>;
impl EntityInputHandler for Password {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut ContextOf,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut ContextOf,
    ) -> Option<UTF16Selection> {
        let end = self.value.encode_utf16().count();
        let start = if self.select_all { 0 } else { end };
        Some(UTF16Selection {
            range: start..end,
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut ContextOf) -> Option<Range<usize>> {
        Some(self.value[..self.mark?].encode_utf16().count()..self.value.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut ContextOf) {
        self.ime.finish(Some(self.target.clone()));
        self.mark = None;
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut ContextOf,
    ) {
        let kind = self.ime.finish(Some(self.target.clone()));
        if self.target.strong_count() != 0
            && kind != preedit::ResultKind::Stale
            && (!text.is_empty() || self.composing())
        {
            self.insert(text, false);
            cx.notify();
        }
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut ContextOf,
    ) {
        if text.is_empty() {
            if self.ime.finish(Some(self.target.clone())) == preedit::ResultKind::Commit {
                self.insert("", false);
                cx.notify();
            }
        } else if self.ime.begin(self.target.clone(), 0..0, 0).is_some() {
            self.insert(text, true);
            cx.notify();
        }
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Rect,
        _: &mut Window,
        _: &mut ContextOf,
    ) -> Option<Rect> {
        Some(bounds)
    }
    fn character_index_for_point(
        &mut self,
        _: Pos,
        _: &mut Window,
        _: &mut ContextOf,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_BYTES, Password};
    #[test]
    fn composed_text_is_replaced_once_and_display_is_always_masked() {
        let mut f = Password::default();
        f.insert("🌊", false);
        f.insert("n", true);
        f.insert("ni", true);
        f.insert("に", false);
        f.insert("e\u{301}", false);
        assert_eq!(f.mask(), "•••");
        f.backspace();
        assert_eq!(&**f.take(), "🌊に");
        assert_eq!(f.mask(), "");
        f.insert("this", false);
        f.select();
        f.insert("that", false);
        assert_eq!(&**f.take(), "that");
    }
    #[test]
    fn reject_invalid_pastes_in_full() {
        for s in ["a\nb".to_string(), "a".repeat(MAX_BYTES)] {
            let mut f = Password::default();
            f.insert("prior", false);
            f.insert(&s, false);
            assert!(f.error.is_some() && f.mask().is_empty());
        }
    }
}
