//! The mask of private words and secrets that published text passes through.
use regex::{Regex, RegexBuilder};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// What stands where a private word or a secret was.
pub const MASK: &str = "[redacted]";

/// A word list that was read whole. Its words are never shown.
pub struct PrivateWords(Vec<(Regex, bool)>);

impl PrivateWords {
    /// `None` where the list cannot be read or one of its patterns is invalid.
    pub fn read(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let patterns = text.lines().filter_map(|line| {
            let word = line.trim();
            if word.is_empty() || word.starts_with('#') {
                return None;
            }
            let (pattern, token) = match word.strip_prefix("re:") {
                Some(pattern) => (pattern.to_owned(), false),
                None => (regex::escape(word), true),
            };
            Some(
                RegexBuilder::new(&pattern)
                    .case_insensitive(true)
                    .build()
                    .map(|regex| (regex, token)),
            )
        });
        patterns.collect::<Result<_, _>>().ok().map(Self)
    }

    /// The list of a program with these variables: the named one, else the computer's default.
    pub fn path(
        named: Option<&OsStr>,
        home: Option<&Path>,
        xdg: Option<&OsStr>,
    ) -> Option<PathBuf> {
        if let Some(named) = named {
            return Some(named.into());
        }
        let xdg = xdg.filter(|value| !value.is_empty());
        if home.is_none() && xdg.is_none() {
            return None;
        }
        let home = home.unwrap_or_else(|| Path::new(""));
        Some(crate::host_projection::config_dir_with_xdg(home, xdg).join("scrub-words.txt"))
    }

    fn spans(&self, text: &str) -> Vec<(usize, usize)> {
        let mut spans = Vec::new();
        for (regex, token) in &self.0 {
            for hit in regex.find_iter(text) {
                if *token
                    && (text[..hit.start()]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_alphanumeric)
                        || text[hit.end()..]
                            .chars()
                            .next()
                            .is_some_and(char::is_alphanumeric))
                {
                    continue;
                }
                spans.push((hit.start(), hit.end()));
            }
        }
        spans.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (start, end) in spans {
            if let Some(last) = merged.last_mut().filter(|last| start < last.1) {
                last.1 = last.1.max(end);
            } else {
                merged.push((start, end));
            }
        }
        merged
    }

    /// The text with every private word and secret replaced.
    pub fn mask(&self, text: &str) -> String {
        let apply = |text: &str, spans: Vec<(usize, usize)>| {
            let mut result = text.to_owned();
            for (start, end) in spans.into_iter().rev() {
                result.replace_range(start..end, MASK);
            }
            result
        };
        // Both policies read the original text. When a secret and a private word are both
        // present their spans cannot be combined from the redactor's output, so the whole
        // string is withheld rather than letting one replacement break the other's match.
        let redacted = crate::redact::redact(text);
        let own = self.spans(text);
        if own.is_empty() {
            let spans = self.spans(&redacted);
            apply(&redacted, spans)
        } else if redacted == text {
            apply(text, own)
        } else {
            MASK.to_owned()
        }
    }
}
