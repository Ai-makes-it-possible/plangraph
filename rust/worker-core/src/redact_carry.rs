//! Redaction of one stream that arrives in parts: what a part leaves open hides the next ones.
use crate::redact_tokens::CREDENTIAL_NAME;
use regex::Regex;
use std::sync::OnceLock;

/// How much of an unfinished line is kept to recognize a marker that two parts share.
const TAIL: usize = 256;

/// The unfinished secret of the parts read so far.
#[derive(Debug, Default)]
pub struct Carry {
    open: Option<Open>,
    tail: String,
}

#[derive(Clone, Copy, Debug)]
enum Open {
    /// A private key block without its END line; `bare` when its BEGIN line held only the marker.
    Pem { bare: bool },
    /// A quoted credential value without its closing quote.
    Quote(char),
    /// A credential value that a trailing backslash carries to the next line.
    Continued,
}

struct Marks {
    /// A BEGIN line: the marker ends it, as in a key; a mention of the marker goes on.
    begin: Regex,
    /// An END marker that ends its line.
    end: Regex,
    assignment: Regex,
    quoted: Regex,
}

const ASSIGNS: &str = r#"["']?[^\S\r\n]*[=:][^\S\r\n]*"#;

/// A quoted value that goes on past its first line: the line does not end like a finished JSON
/// value. The quote may end its line or be followed by blanks.
fn first_line(quote: char) -> String {
    let rest = r#"(?:(?:[^Q\\\n]|\\(?s:.))*(?:\\.|[^Q\\\s}\]]))?[^\S\n]*\n"#;
    [
        r#"Q(?:(?:\\.|[^\\\s"'),\]}])"#,
        rest,
        r#"|[^\S\n]+(?:\\.|[^Q\\\s}\]])"#,
        rest,
        r#"|[^\S\n]*\n)(?:[^Q\\]|\\(?s:.))*(?:(Q)|\\?\z)"#,
    ]
    .concat()
    .replace('Q', &quote.to_string())
}

fn marks() -> &'static Marks {
    static MARKS: OnceLock<Marks> = OnceLock::new();
    MARKS.get_or_init(|| {
        let compile = |pattern: String| Regex::new(&pattern).expect("carry pattern compiles");
        let assignment = format!(r"(?i)\b{CREDENTIAL_NAME}{ASSIGNS}");
        Marks {
            begin: compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----[^\S\n]*(?:\n|\z)".into()),
            end: compile(r"(?m)-----END [A-Z ]*PRIVATE KEY-----[^\S\n]*$".into()),
            quoted: compile(format!(
                r"(?i)\b({CREDENTIAL_NAME}{ASSIGNS})(?:{}|{})",
                first_line('"'),
                first_line('\'')
            )),
            assignment: compile(assignment),
        }
    })
}

/// Whether only blanks precede `at` on its line.
fn starts_line(text: &str, at: usize) -> bool {
    let line = text[..at].rfind('\n').map_or(0, |end| end + 1);
    text[line..at].trim().is_empty()
}

/// Whether the quote at `at` opens a string: an even number of the same quote precedes it on its
/// line. In `echo 'password='` the quote after the name closes one.
fn opens(text: &str, at: usize, quote: u8) -> bool {
    let bytes = text.as_bytes();
    let line = text[..at].rfind('\n').map_or(0, |end| end + 1);
    let mut open = false;
    let mut escaped = false;
    for index in line..at {
        let apostrophe = quote == b'\''
            && index > 0
            && bytes[index - 1].is_ascii_alphanumeric()
            && bytes[index + 1].is_ascii_alphanumeric();
        if bytes[index] == quote && !escaped && !apostrophe {
            open = !open;
        }
        escaped = !escaped && bytes[index] == b'\\';
    }
    !open
}

struct Quoted {
    /// Where the opening quote stands and where the value ends.
    at: usize,
    end: usize,
    quote: char,
    closed: bool,
}

/// The quoted credential values that run over several lines, outermost first.
fn quoted_values(text: &str) -> impl Iterator<Item = Quoted> + '_ {
    let mut from = 0;
    std::iter::from_fn(move || loop {
        let found = marks().quoted.captures_at(text, from)?;
        let at = found.get(1)?.end();
        let quote = text.as_bytes()[at];
        let blank = text[at + 1..].starts_with(char::is_whitespace);
        if blank && !opens(text, at, quote) {
            from = at + 1;
            continue;
        }
        from = found.get(0)?.end();
        return Some(Quoted {
            at,
            end: from,
            quote: char::from(quote),
            closed: found.get(2).or_else(|| found.get(3)).is_some(),
        });
    })
}

/// Replace each quoted credential value over several lines, to its closing quote or the end.
pub(crate) fn hide_quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for value in quoted_values(text) {
        out.push_str(&text[done..value.at]);
        out.push_str("[REDACTED]");
        done = value.end;
    }
    out.push_str(&text[done..]);
    out
}

/// Whether a backslash carries the line on; a read can end between its CR and its LF.
fn continued(line: &str) -> bool {
    line.ends_with(['\n', '\r']) && line.trim_end_matches(['\n', '\r']).ends_with('\\')
}

/// End of the first END line from `from` on that closes a block whose BEGIN line was `bare`.
fn footer(text: &str, from: usize, bare: bool) -> Option<usize> {
    marks()
        .end
        .find_iter(&text[from..])
        .find(|end| !bare || starts_line(text, from + end.start()))
        .map(|end| from + end.end())
}

impl Carry {
    /// Whether the next part starts inside a secret.
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Redact the next part of the stream with `redact` for what lies outside the secret carried
    /// over from earlier parts. A part may end inside a line.
    pub fn redact(&mut self, part: &str, redact: impl Fn(&str) -> String) -> String {
        let held = self.tail.len();
        let joined = std::mem::take(&mut self.tail) + part;
        if !joined.ends_with('\n') {
            let mut start = joined.len().saturating_sub(TAIL);
            while !joined.is_char_boundary(start) {
                start += 1;
            }
            self.tail = joined[start..].to_owned();
        }
        let Some(from) = self.close(&joined, held) else {
            return String::new();
        };
        let shown = from.max(held);
        match left_open(&joined[from..]) {
            None => redact(&joined[shown..]),
            Some((at, open)) => {
                self.open = Some(open);
                if matches!(open, Open::Continued) {
                    return redact(&joined[shown..]);
                }
                redact(&joined[shown..shown.max(from + at)]) + "[REDACTED]"
            }
        }
    }

    /// Where the carried secret ends in `text`, whose first `held` bytes were read before; nothing
    /// when it goes on past this part.
    fn close(&mut self, text: &str, held: usize) -> Option<usize> {
        let end = match self.open {
            None => 0,
            Some(Open::Pem { bare }) => footer(text, 0, bare)?,
            Some(Open::Quote(quote)) => {
                let before = text[..held].bytes().rev().take_while(|byte| *byte == b'\\');
                let mut escaped = before.count() % 2 == 1;
                let found = text[held..].char_indices().find(|(_, found)| {
                    let closes = !escaped && *found == quote;
                    escaped = !escaped && *found == '\\';
                    closes
                });
                held + found?.0 + quote.len_utf8()
            }
            Some(Open::Continued) => {
                let mut seen = 0;
                text.split_inclusive('\n').find(|line| {
                    seen += line.len();
                    line.ends_with('\n') && !continued(line)
                })?;
                seen - 1
            }
        };
        self.open = None;
        Some(end)
    }
}

/// What `text` leaves unfinished at its end, and where that starts to be hidden. Of two open
/// secrets the outer one, which starts first, counts.
fn left_open(text: &str) -> Option<(usize, Open)> {
    let marks = marks();
    let mut from = 0;
    let mut pem = None;
    while let Some(begin) = marks.begin.find_at(text, from) {
        let bare = starts_line(text, begin.start());
        match footer(text, begin.end(), bare) {
            Some(end) => from = end,
            None => {
                pem = Some((begin.start(), Open::Pem { bare }));
                break;
            }
        }
    }
    let quoted = quoted_values(text)
        .find(|value| !value.closed)
        .map(|value| (value.at, Open::Quote(value.quote)));
    let secret = pem.into_iter().chain(quoted).min_by_key(|(at, _)| *at);
    secret.or_else(|| {
        text.split_inclusive('\n')
            .rev()
            .take_while(|line| continued(line))
            .any(|line| marks.assignment.is_match(line))
            .then_some((text.len(), Open::Continued))
    })
}

#[cfg(test)]
#[path = "redact_carry_tests.rs"]
mod tests;
