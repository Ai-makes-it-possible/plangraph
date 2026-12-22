//! Pure compatibility rules for historical offline seat evidence.

use regex::Regex;
use std::{collections::BTreeSet, sync::LazyLock};

/// The last eligible verdict line and its recognized decision, if any.
#[derive(Debug, PartialEq, Eq)]
pub struct Verdict {
    pub accepted: Option<bool>,
    pub line: usize,
}

impl Verdict {
    /// Whether this verdict is an explicit acceptance.
    pub fn accepts(&self) -> bool {
        self.accepted == Some(true)
    }
}

/// Admit only the names recognized by the historical verdict tool.
pub fn is_canonical_family(family: &str) -> bool {
    matches!(
        family,
        "openai"
            | "xiaomi"
            | "meta"
            | "deepseek"
            | "alibaba"
            | "google"
            | "anthropic"
            | "zhipu"
            | "nvidia"
            | "xai"
            | "subq"
    )
}

/// Return the sorted normalized writers without the requested independent coverage.
pub fn coverage(writers: &[&str], seats: &[&str], need: usize, sensitive: bool) -> Vec<String> {
    /// Normalize and deduplicate family names as the historical coverage helper does.
    fn families(names: &[&str]) -> BTreeSet<String> {
        names
            .iter()
            .map(|name| trim(name))
            .filter(|name| !name.is_empty())
            .map(str::to_lowercase)
            .collect()
    }

    let seats = families(seats);
    families(writers)
        .into_iter()
        .filter(|writer| {
            let others = || seats.iter().filter(|seat| *seat != writer);
            others().count() < need || (sensitive && !others().any(|seat| seat != "anthropic"))
        })
        .collect()
}

/// Include the C0 separators Python treats as whitespace.
fn space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\x1c'..='\x1f')
}

/// Trim with historical review whitespace rules.
fn trim(text: &str) -> &str {
    text.trim_matches(space)
}

/// Count lines the way Python splitlines does, including CRLF as one separator.
pub fn lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        if let Some((index, separator)) = rest.char_indices().find(|&(_, c)| {
            matches!(c, '\n' | '\r' | '\x0b'..='\x0c' | '\x1c'..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}')
        }) {
            let line = &rest[..index];
            rest = &rest[index + separator.len_utf8()..];
            if separator == '\r' {
                rest = rest.strip_prefix('\n').unwrap_or(rest);
            }
            Some(line)
        } else {
            Some(std::mem::take(&mut rest))
        }
    })
}

/// Identify a fence and its tail after up to three literal spaces.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let stripped = line.trim_start_matches(' ');
    if line.len() - stripped.len() > 3 {
        return None;
    }
    let first = stripped.chars().next()?;
    if !matches!(first, '`' | '~') {
        return None;
    }
    let count = stripped.bytes().take_while(|&b| b == first as u8).count();
    (count >= 3).then(|| (first, count, &stripped[count..]))
}

/// Find the final eligible line, retaining the historical whitespace and line numbering.
pub fn parse_verdict(text: &str) -> Option<Verdict> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^[\s\x1c-\x1f>#*_`-]*verd[iİı]ct[*_`]*(?:[\s\x1c-\x1f*_`]*:[\s\x1c-\x1f*_`]*(.*)|[ \t]+([*_`]*(?:[a-zİı]+|request[ _-]+changes|no[ -]+go)[*_`]*[.,;:!]*[ \t]*))$"
    ).unwrap()
    });
    let mut active_fence = None;
    let mut last = None;
    for (index, raw) in lines(text).enumerate() {
        if let Some((marker, len)) = active_fence {
            if fence(raw).is_some_and(|(c, count, tail)| {
                c == marker && count >= len && tail.trim_matches([' ', '\t']).is_empty()
            }) {
                active_fence = None;
            }
        } else if let Some((marker, len, _)) = fence(raw) {
            active_fence = Some((marker, len));
        } else if !raw.trim_start_matches(space).starts_with('>') {
            if let Some(captures) = LINE.captures(raw) {
                let tail = captures
                    .get(1)
                    .or_else(|| captures.get(2))
                    .unwrap()
                    .as_str();
                last = Some((index, trim(tail).trim_start_matches(['*', '_', '`'])));
            }
        }
    }
    last.map(|(line, text)| Verdict {
        accepted: acceptance(text),
        line,
    })
}

/// Apply the legacy word-end and template exclusions after a candidate token.
fn word_end(tail: &str) -> bool {
    (tail.is_empty() || tail.starts_with(|c| space(c) || ".,;:!)(*_`—–-".contains(c)))
        && !tail.trim_start_matches(space).starts_with(['|', '/'])
}

/// Match Python's regex word characters, including alphanumeric Unicode and underscore.
fn word(c: char) -> bool {
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\pL\pN_]$").unwrap());
    WORD.is_match(c.encode_utf8(&mut [0; 4]))
}

/// Search for a severity label at a Python word boundary.
fn label(pattern: &Regex, text: &str) -> bool {
    let mut previous_word = false;
    for (index, c) in text.char_indices() {
        let current_word = word(c);
        if previous_word != current_word && pattern.is_match(&text[index..]) {
            return true;
        }
        previous_word = current_word;
    }
    false
}

/// Interpret only the first eligible decision token and its allowed LOW qualifier.
fn acceptance(text: &str) -> Option<bool> {
    static REQUEST: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^request[\s\x1c-\x1f_-]+changes").unwrap());
    static NO_GO: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^no(?:-|[\s\x1c-\x1f]+)go").unwrap());
    static FIRST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[a-zİı]+").unwrap());
    static BLOCKING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^[*_`]*(?:cr[iİı]t[iİı]cal|h[iİı]gh|med|med[iİı]um|major|blocker)[*_`]*[\s\x1c-\x1f]*(?:[:(]|[-–—][\s\x1c-\x1f])"
    ).unwrap()
    });
    static LOW: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^[*_`]*(?:low|lows|n[iİı]t|n[iİı]ts|m[iİı]nor)[*_`]*(?:[\s\x1c-\x1f]+only[*_`]*)?[\s\x1c-\x1f]*[:(]"
    ).unwrap()
    });

    if REQUEST
        .find(text)
        .is_some_and(|token| word_end(&text[token.end()..]))
    {
        return Some(false);
    }
    if let Some(token) = NO_GO.find(text) {
        let tail = &text[token.end()..];
        if !tail.starts_with(word) {
            return word_end(tail).then_some(false);
        }
    }
    let token = FIRST.find(text)?;
    let tail = &text[token.end()..];
    if !word_end(tail) {
        return None;
    }
    match token.as_str().to_lowercase().as_str() {
        "pass" | "approve" | "accept" | "go" => Some(true),
        "fix" | "change" | "changes" => Some(label(&LOW, tail) && !label(&BLOCKING, tail)),
        "fail" | "halt" | "reject" | "no" | "blocked" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
