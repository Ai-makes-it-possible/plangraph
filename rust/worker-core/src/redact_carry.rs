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
            begin: compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----[^\S\r\n]*(?:\r\n|\n|\r|\z)".into()),
            end: compile(r"(?m)-----END [A-Z ]*PRIVATE KEY-----[^\S\r\n]*(?:\r|$)".into()),
            quoted: compile(format!(
                r"(?i)\b({CREDENTIAL_NAME}{ASSIGNS})(?:{}|{})",
                first_line('"'),
                first_line('\'')
            )),
            assignment: compile(assignment),
        }
    })
}

/// Where the line that holds `at` starts.
fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind(['\n', '\r']).map_or(0, |end| end + 1)
}

/// The lines of `text` with their ends: LF, CR LF or a CR alone.
fn lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    for (at, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' || (*byte == b'\r' && bytes.get(at + 1) != Some(&b'\n')) {
            lines.push(&text[start..=at]);
            start = at + 1;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// Whether only blanks precede `at` on its line.
fn starts_line(text: &str, at: usize) -> bool {
    text[line_start(text, at)..at].trim().is_empty()
}

/// Whether the quote at `at` opens a string: an even number of the same quote precedes it on its
/// line. In `echo 'password='` the quote after the name closes one. What a finished string of
/// the other quote holds does not count, and neither does an apostrophe in a word.
fn opens(text: &str, at: usize, quote: u8) -> bool {
    let bytes = text.as_bytes();
    let mut escaped = false;
    let mut quotes = Vec::new();
    for index in line_start(text, at)..at {
        let apostrophe = bytes[index] == b'\''
            && index > 0
            && bytes[index - 1].is_ascii_alphanumeric()
            && bytes[index + 1].is_ascii_alphanumeric();
        if matches!(bytes[index], b'"' | b'\'') && !escaped && !apostrophe {
            quotes.push(bytes[index]);
        }
        escaped = !escaped && bytes[index] == b'\\';
    }
    let mut open = false;
    let mut next = 0;
    while next < quotes.len() {
        if quotes[next] == quote {
            open = !open;
        } else if !open {
            let closing = quotes[next + 1..].iter().position(|q| *q == quotes[next]);
            next += closing.map_or(0, |found| found + 1);
        }
        next += 1;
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

/// The quoted credential values from `from` on that run over several lines. A quote can be
/// read as closing one value and as opening the next; both readings are reported.
fn quoted_values(text: &str, from: usize) -> impl Iterator<Item = Quoted> + '_ {
    let mut search = from;
    std::iter::from_fn(move || loop {
        let found = marks().quoted.captures_at(text, search)?;
        let at = found.get(1)?.end();
        let quote = text.as_bytes()[at];
        search = at + 1;
        let blank = text[at + 1..].starts_with(char::is_whitespace);
        if blank && !opens(text, at, quote) {
            continue;
        }
        return Some(Quoted {
            at,
            end: found.get(0)?.end(),
            quote: char::from(quote),
            closed: found.get(2).or_else(|| found.get(3)).is_some(),
        });
    })
}

/// Replace each quoted credential value over several lines, to its closing quote or the end.
pub(crate) fn hide_quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for value in quoted_values(text, 0) {
        if value.at >= done {
            out.push_str(&text[done..value.at]);
            out.push_str("[REDACTED]");
        }
        done = done.max(value.end);
    }
    out.push_str(&text[done..]);
    out
}

/// Replace each private key block that a bare BEGIN line opens and an END line closes: a line
/// that only mentions the END marker does not end it.
pub(crate) fn hide_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    let mut from = 0;
    while let Some(begin) = marks().begin.find_at(text, from) {
        from = begin.end();
        if !starts_line(text, begin.start()) {
            continue;
        }
        if let Some(end) = footer(text, from, true, 0) {
            out.push_str(&text[done..begin.start()]);
            out.push_str("[REDACTED]");
            done = text[..end].trim_end().len();
            from = end;
        }
    }
    out.push_str(&text[done..]);
    out
}

/// Whether a backslash carries the line on; a read can end between its CR and its LF.
fn continued(line: &str) -> bool {
    line.ends_with(['\n', '\r']) && line.trim_end_matches(['\n', '\r']).ends_with('\\')
}

/// End of the first END line from `from` on that closes a block whose BEGIN line was `bare`
/// and ends behind `after`.
fn footer(text: &str, from: usize, bare: bool, after: usize) -> Option<usize> {
    marks()
        .end
        .find_iter(&text[from..])
        .find(|end| from + end.end() > after && (!bare || starts_line(text, from + end.start())))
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
        let mut shown = from.max(held);
        let mut out = String::new();
        // A secret that began in kept text and ends in this part: `redact` sees only its end.
        let straddling = complete(&joined, from)
            .into_iter()
            .filter(|(at, end)| *at < shown && *end > shown)
            .map(|(_, end)| end)
            .max();
        if let Some(end) = straddling {
            out.push_str("[REDACTED]");
            shown = end;
        }
        match left_open(&joined, from) {
            None => out + &redact(&joined[shown..]),
            Some((at, open)) => {
                self.open = Some(open);
                if matches!(open, Open::Continued) {
                    return out + &redact(&joined[shown..]);
                }
                out + &redact(&joined[shown..shown.max(at)]) + "[REDACTED]"
            }
        }
    }

    /// Where the carried secret ends in `text`, whose first `held` bytes were read before; nothing
    /// when it goes on past this part.
    fn close(&mut self, text: &str, held: usize) -> Option<usize> {
        let end = match self.open {
            None => 0,
            Some(Open::Pem { bare }) => footer(text, 0, bare, held)?,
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
                lines(text).into_iter().find(|line| {
                    seen += line.len();
                    seen > held && line.ends_with(['\n', '\r']) && !continued(line)
                })?;
                seen - 1
            }
        };
        self.open = None;
        Some(end)
    }
}

/// Where each secret over several lines that `text` holds in full from `from` on starts and ends.
fn complete(text: &str, from: usize) -> Vec<(usize, usize)> {
    let marks = marks();
    let mut found = Vec::new();
    let mut next = 0;
    while let Some(begin) = marks.begin.find_at(text, next) {
        next = begin.end();
        if let Some(end) = footer(text, next, starts_line(text, begin.start()), 0) {
            found.push((begin.start(), end));
            next = end;
        }
    }
    // The quote that closed the carried value may open the next one.
    let quoted = quoted_values(text, line_start(text, from.saturating_sub(1)))
        .filter(|value| value.closed && value.at + 1 >= from);
    found.extend(quoted.map(|value| (value.at, value.end)));
    let mut offset = 0;
    let mut run = None;
    let mut named = false;
    for line in lines(text) {
        let start = offset;
        offset += line.len();
        if continued(line) {
            run.get_or_insert(start);
            named |= marks.assignment.is_match(line);
        } else if let Some(first) = run.take() {
            if std::mem::take(&mut named) {
                found.push((first, offset));
            }
        }
    }
    found
}

/// What `text` leaves unfinished at its end from `from` on, and where that starts to be hidden.
/// Of two open secrets the outer one, which starts first, counts.
fn left_open(text: &str, from: usize) -> Option<(usize, Open)> {
    let marks = marks();
    let mut next = from;
    let mut pem = None;
    while let Some(begin) = marks.begin.find_at(text, next) {
        let bare = starts_line(text, begin.start());
        match footer(text, begin.end(), bare, 0) {
            Some(end) => next = end,
            None => {
                pem = Some((begin.start(), Open::Pem { bare }));
                break;
            }
        }
    }
    let quoted = quoted_values(text, line_start(text, from.saturating_sub(1)))
        .find(|value| !value.closed && value.at + 1 >= from)
        .map(|value| (value.at, Open::Quote(value.quote)));
    let secret = pem.into_iter().chain(quoted).min_by_key(|(at, _)| *at);
    secret.or_else(|| {
        lines(&text[from..])
            .into_iter()
            .rev()
            .take_while(|line| continued(line))
            .any(|line| marks.assignment.is_match(line))
            .then_some((text.len(), Open::Continued))
    })
}

#[cfg(test)]
#[path = "redact_carry_tests.rs"]
mod tests;
