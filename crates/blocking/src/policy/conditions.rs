use super::{CompileError, Flavor, Source, Target};

/// Resolve uBO conditions after the fetcher expands same-directory includes.
/// Preserve source line numbers. A malformed directive invalidates the list.
pub fn preprocess(text: &str, target: Target) -> String {
    expand(text, target).unwrap_or_default()
}

pub(super) fn resolve(source: &Source<'_>, target: Target) -> Result<String, CompileError> {
    expand(source.text, target).map_err(|line| CompileError::Directive {
        id: source.id.to_owned(),
        line,
    })
}

fn expand(text: &str, target: Target) -> Result<String, u32> {
    if text.len() > super::LIST_LIMIT {
        return Err(1);
    }
    let mut result = String::with_capacity(text.len());
    let mut stack = Vec::new();
    let mut active = true;
    for (index, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let number = index as u32 + 1;
        let directive = line.trim();
        if let Some(condition) = directive.strip_prefix("!#if") {
            if stack.len() >= 32 || !condition.starts_with(char::is_whitespace) {
                return Err(number);
            }
            let mut parser = Condition {
                text: condition,
                target,
            };
            let take = parser.or(0).ok_or(number)?;
            if !parser.text.trim().is_empty() {
                return Err(number);
            }
            stack.push((active, false, number));
            active &= take;
        } else if directive == "!#else" {
            let (parent, seen, _) = stack.last_mut().ok_or(number)?;
            if *seen {
                return Err(number);
            }
            *seen = true;
            active = *parent && !active;
        } else if directive == "!#endif" {
            active = stack.pop().ok_or(number)?.0;
        } else if directive.starts_with("!#include") {
            return Err(number);
        } else if active {
            result.push_str(line);
        }
        result.push('\n');
    }
    if !text.ends_with('\n') {
        result.pop();
    }
    match stack.last() {
        Some((_, _, line)) => Err(*line),
        None => Ok(result),
    }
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
