//! Redaction of one stream that arrives in parts: what a part leaves open hides the next ones.
use crate::redact_tokens::CREDENTIAL_NAME;
use regex::Regex;
use std::sync::OnceLock;

/// The unfinished secret of the parts read so far.
#[derive(Debug, Default)]
pub struct Carry(Option<Open>);

#[derive(Clone, Copy, Debug)]
enum Open {
    /// A private key block without its END line.
    Pem,
    /// A quoted credential value without its closing quote.
    Quote(char),
    /// A credential value that a trailing backslash carries to the next line.
    Continued,
}

struct Marks {
    /// A BEGIN line: the marker ends it, as in a key; a mention of the marker goes on.
    begin: Regex,
    end: Regex,
    assignment: Regex,
    open_double: Regex,
    open_single: Regex,
}

const ASSIGNS: &str = r#"["']?[^\S\r\n]*[=:][^\S\r\n]*"#;

/// The first line of a quoted value that goes on: something follows the quote, and the line does
/// not end like a finished JSON value. `"TOKEN=" file` and `{"c":"TOKEN='x"}` open nothing.
fn first_line(quote: char) -> String {
    [
        r#"Q(?:\\.|[^\\\s"'),\]}])(?:(?:[^Q\\\n]|\\(?s:.))*(?:\\.|[^Q\\\s}\]]))?[^\S\n]*\n"#,
        r#"(?:[^Q\\]|\\(?s:.))*"#,
    ]
    .concat()
    .replace('Q', &quote.to_string())
}

/// The quoted credential value that runs over several lines, to its closing quote or the end.
pub(crate) fn quoted_over_lines() -> String {
    format!(
        r#"(?i)\b({CREDENTIAL_NAME}{ASSIGNS})(?:{}(?:"|\z)|{}(?:'|\z))"#,
        first_line('"'),
        first_line('\'')
    )
}

fn marks() -> &'static Marks {
    static MARKS: OnceLock<Marks> = OnceLock::new();
    MARKS.get_or_init(|| {
        let compile = |pattern: String| Regex::new(&pattern).expect("carry pattern compiles");
        let assignment = format!(r"(?i)\b{CREDENTIAL_NAME}{ASSIGNS}");
        Marks {
            begin: compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----[^\S\n]*(?:\n|\z)".into()),
            end: compile("-----END [A-Z ]*PRIVATE KEY-----".into()),
            open_double: compile(format!(r"{assignment}{}\z", first_line('"'))),
            open_single: compile(format!(r"{assignment}{}\z", first_line('\''))),
            assignment: compile(assignment),
        }
    })
}

fn continued(line: &str) -> bool {
    line.strip_suffix('\n')
        .is_some_and(|line| line.strip_suffix('\r').unwrap_or(line).ends_with('\\'))
}

impl Carry {
    /// Whether the next part starts inside a secret.
    pub fn is_open(&self) -> bool {
        self.0.is_some()
    }

    /// Redact the next part of the stream, which ends where a line ends, with `redact` for what
    /// lies outside the secret carried over from earlier parts.
    pub fn redact(&mut self, part: &str, redact: impl Fn(&str) -> String) -> String {
        let Some(rest) = self.close(part) else {
            return String::new();
        };
        self.0 = left_open(rest);
        redact(rest)
    }

    /// The text after the carried secret, or nothing when it goes on past this part.
    fn close<'a>(&mut self, part: &'a str) -> Option<&'a str> {
        let end = match self.0 {
            None => 0,
            Some(Open::Pem) => marks().end.find(part)?.end(),
            Some(Open::Quote(quote)) => {
                let mut escaped = false;
                let found = part.char_indices().find(|(_, found)| {
                    let closes = !escaped && *found == quote;
                    escaped = !escaped && *found == '\\';
                    closes
                });
                found?.0 + quote.len_utf8()
            }
            Some(Open::Continued) => {
                let mut seen = 0;
                let last = part.split_inclusive('\n').find(|line| {
                    seen += line.len();
                    !continued(line)
                })?;
                seen - usize::from(last.ends_with('\n'))
            }
        };
        self.0 = None;
        Some(&part[end..])
    }
}

/// What `text` leaves unfinished at its end.
fn left_open(text: &str) -> Option<Open> {
    let marks = marks();
    let last = |pattern: &Regex| pattern.find_iter(text).last().map(|found| found.start());
    if last(&marks.begin).is_some_and(|begin| last(&marks.end).is_none_or(|end| end < begin)) {
        return Some(Open::Pem);
    }
    if marks.open_double.is_match(text) {
        return Some(Open::Quote('"'));
    }
    if marks.open_single.is_match(text) {
        return Some(Open::Quote('\''));
    }
    let logical = text
        .split_inclusive('\n')
        .rev()
        .take_while(|line| continued(line));
    logical
        .into_iter()
        .any(|line| marks.assignment.is_match(line))
        .then_some(Open::Continued)
}

#[cfg(test)]
#[path = "redact_carry_tests.rs"]
mod tests;
