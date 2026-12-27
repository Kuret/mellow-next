//! Single-line input shared by Finder, renaming, and Find in page.
//! Store byte offsets internally, exchange UTF-16 ranges with the OS, move by
//! grapheme cluster so Backspace cannot strand a combining mark or half an emoji.
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Default)]
struct Value {
    text: String,
    anchor: usize,
    caret: usize,
}

#[derive(Default)]
pub struct Line {
    value: Value,
    mark: Option<Range<usize>>,
    undo: Vec<Value>,
    redo: Vec<Value>,
}

fn byte(s: &str, offset: usize) -> usize {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > offset {
            return i;
        }
    }
    s.len()
}
fn plain(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace(['\n', '\r', '\t'], " ")
        .chars()
        .filter(|c| !mellow_address::unsafe_text(*c))
        .collect()
}
impl Line {
    pub fn new(text: &str) -> Self {
        let mut line = Self::default();
        line.insert(None, text, None);
        line.undo.clear();
        line.all();
        line
    }
    pub fn text(&self) -> &str {
        &self.value.text
    }
    pub fn caret(&self) -> usize {
        self.value.caret
    }
    pub fn reversed(&self) -> bool {
        self.value.anchor > self.value.caret
    }
    pub fn mark(&self) -> Option<Range<usize>> {
        self.mark.clone()
    }
    pub fn unmark(&mut self) {
        self.mark = None;
    }
    pub fn selected(&self) -> Range<usize> {
        let v = &self.value;
        v.anchor.min(v.caret)..v.anchor.max(v.caret)
    }
    pub fn selection(&self) -> &str {
        &self.text()[self.selected()]
    }
    pub fn utf16(&self, r: Range<usize>) -> Range<usize> {
        let pos = |n| self.text()[..n].encode_utf16().count();
        pos(r.start)..pos(r.end)
    }
    pub fn bytes(&self, r: Range<usize>) -> Range<usize> {
        let a = byte(self.text(), r.start);
        let b = byte(self.text(), r.end);
        a.min(b)..a.max(b)
    }
    pub fn select(&mut self, r: Range<usize>) {
        let range = self.bytes(r);
        self.value.anchor = range.start;
        self.value.caret = range.end;
    }
    pub fn all(&mut self) {
        self.value.anchor = 0;
        self.value.caret = self.text().len();
    }
    pub fn place(&mut self, n: usize, extend: bool) {
        let n = self.text().floor_char_boundary(n.min(self.text().len()));
        self.value.caret = n;
        if !extend {
            self.value.anchor = n;
        }
        self.unmark();
    }
    pub fn word(&mut self, n: usize) {
        if let Some((i, part)) = self
            .text()
            .split_word_bound_indices()
            .find(|(i, w)| n < *i + w.len())
        {
            self.value.caret = i + part.len();
            self.value.anchor = i;
        }
    }
    pub fn insert(
        &mut self,
        replace: Option<Range<usize>>,
        raw: &str,
        marked: Option<Range<usize>>,
    ) {
        let r = replace
            .map(|r| self.bytes(r))
            .or_else(|| self.mark.clone())
            .unwrap_or_else(|| self.selected());
        let next = plain(raw);
        if self.text().len() - r.len() + next.len() > mellow_address::MAX_ADDRESS {
            return;
        }
        if self.mark.is_none() {
            if self.undo.len() == 48 {
                self.undo.remove(0);
            }
            self.undo.push(self.value.clone());
            self.redo.clear();
        }
        let start = r.start;
        let end = start + next.len();
        self.value.text.replace_range(r, &next);
        self.mark = None;
        self.value.caret = end;
        self.value.anchor = end;
        if let Some(r) = marked
            && !next.is_empty()
        {
            self.mark = Some(start..end);
            self.value.caret = start + byte(&next, r.end);
            self.value.anchor = start + byte(&next, r.start);
        }
    }
    pub fn undo(&mut self, redo: bool) {
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(old) = from.pop() {
            to.push(std::mem::replace(&mut self.value, old));
            self.mark = None;
        }
    }
    pub fn step(&mut self, forward: bool, extend: bool, word: bool) {
        let s = self.text();
        let k = self.caret();
        let sel = self.selected();
        let n = if !extend && !sel.is_empty() {
            if forward { sel.end } else { sel.start }
        } else if forward && word {
            s[k..]
                .unicode_word_indices()
                .next()
                .map_or(s.len(), |(i, w)| k + i + w.len())
        } else if word {
            s[..k]
                .unicode_word_indices()
                .next_back()
                .map_or(0, |(i, _)| i)
        } else if forward {
            s[k..]
                .grapheme_indices(true)
                .nth(1)
                .map_or(s.len(), |(i, _)| k + i)
        } else {
            s[..k]
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i)
        };
        self.place(n, extend)
    }
    pub fn erase(&mut self, forward: bool, word: bool) {
        if self.selected().is_empty() {
            self.step(forward, true, word);
        }
        if !self.selected().is_empty() {
            self.insert(None, "", None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edit_a_selected_address_by_grapheme_and_word() {
        let mut line = Line::new("example.net");
        line.insert(None, "Zaandam 🧑‍🍳e\u{301}", None);
        line.erase(false, false);
        assert_eq!(line.text(), "Zaandam 🧑‍🍳");
        line.erase(false, false);
        assert_eq!(line.text(), "Zaandam ");
        line.step(false, true, true);
        assert_eq!(line.selection(), "Zaandam ");
        line.insert(None, "東京", None);
        line.undo(false);
        assert_eq!(line.selection(), "Zaandam ");
        line.undo(true);
        assert_eq!(line.text(), "東京");
        line.word(0);
        assert!(!line.selection().is_empty());
    }
    #[test]
    fn utf16_input_ranges_never_cut_a_multibyte_character() {
        let mut line = Line::new("x🪴ya");
        assert_eq!(line.utf16(1..5), 1..3);
        assert_eq!(line.bytes(2..usize::MAX), 1..7);
        line.select(3..4);
        line.insert(None, "てす", Some(2..2));
        assert_eq!(line.utf16(line.mark().unwrap()), 3..5);
        line.insert(None, "テスト", None);
        assert_eq!(line.text(), "x🪴テストa");
        line.undo(false);
        assert_eq!(line.text(), "x🪴ya");
        assert_eq!(line.selection(), "y");
        line.insert(None, "multi\r\nline\u{202e}", None);
        assert_eq!(line.text(), "x🪴multi linea");
        line.all();
        line.insert(None, &"a".repeat(8193), None);
        assert_eq!(line.selection(), "x🪴multi linea");
    }
}
