use super::{Flavor, Target};

/// Resolve uBO conditions after the fetcher expands same-directory includes.
/// Preserve source line numbers. A malformed directive invalidates the list.
pub fn preprocess(text: &str, target: Target) -> String {
    expand(text, target).unwrap_or_default()
}

pub(super) fn expand(text: &str, target: Target) -> Option<String> {
    if text.len() > super::LIST_LIMIT {
        return None;
    }
    let mut result = String::with_capacity(text.len());
    let mut stack = Vec::new();
    let mut active = true;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let directive = line.trim();
        if let Some(condition) = directive.strip_prefix("!#if") {
            if stack.len() >= 32 || !condition.starts_with(char::is_whitespace) {
                return None;
            }
            let mut parser = Condition {
                text: condition,
                target,
            };
            let take = parser.or(0)?;
            if !parser.text.trim().is_empty() {
                return None;
            }
            stack.push((active, false));
            active &= take;
        } else if directive == "!#else" {
            let (parent, seen) = stack.last_mut()?;
            if *seen {
                return None;
            }
            *seen = true;
            active = *parent && !active;
        } else if directive == "!#endif" {
            active = stack.pop()?.0;
        } else if directive.starts_with("!#include") {
            return None;
        } else if active {
            result.push_str(line);
        }
        result.push('\n');
    }
    if !text.ends_with('\n') {
        result.pop();
    }
    stack.is_empty().then_some(result)
}

struct Condition<'a> {
    text: &'a str,
    target: Target,
}

impl Condition<'_> {
    fn take(&mut self, token: &str) -> bool {
        self.text = self.text.trim_start();
        if let Some(rest) = self.text.strip_prefix(token) {
            self.text = rest;
            return true;
        }
        false
    }

    fn or(&mut self, depth: u8) -> Option<bool> {
        let mut v = self.and(depth)?;
        while self.take("||") {
            v |= self.and(depth)?;
        }
        Some(v)
    }

    fn and(&mut self, depth: u8) -> Option<bool> {
        let mut v = self.atom(depth)?;
        while self.take("&&") {
            v &= self.atom(depth)?;
        }
        Some(v)
    }

    fn atom(&mut self, depth: u8) -> Option<bool> {
        if depth >= 32 {
            return None;
        }
        if self.take("!") {
            return Some(!self.atom(depth + 1)?);
        }
        if self.take("(") {
            let value = self.or(depth + 1)?;
            return self.take(")").then_some(value);
        }
        let end = self
            .text
            .find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-'))
            .unwrap_or(self.text.len());
        let (name, rest) = self.text.split_at(end);
        self.text = rest;
        Some(match name {
            "" => return None,
            "true" | "ext_ublock" => true,
            "env_mobile" => self.target.mobile,
            "env_chromium" => self.target.flavor == Flavor::Chromium,
            "env_firefox" | "env_gecko" => self.target.flavor == Flavor::Gecko,
            "env_safari" | "env_webkit" => self.target.flavor == Flavor::WebKit,
            "env_ladybird" => self.target.flavor == Flavor::Ladybird,
            _ => false,
        })
    }
}
