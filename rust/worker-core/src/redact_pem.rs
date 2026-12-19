use super::REDACTED;
use regex::{Match, Regex};
use std::{borrow::Cow, sync::OnceLock};

/// Locate the enclosing markers without testing nested openings inside a block.
fn markers() -> &'static (Regex, Regex) {
    static MARKERS: OnceLock<(Regex, Regex)> = OnceLock::new();
    MARKERS.get_or_init(|| {
        (
            Regex::new(r"-----BEGIN [A-Z ]*PRIVATE KEY-----").unwrap(),
            Regex::new(r"-----END [A-Z ]*PRIVATE KEY-----").unwrap(),
        )
    })
}

/// Read the next delimiter and account for the bytes in its search range in tests.
fn next<'a>(marker: &Regex, text: &'a str, from: usize) -> Option<Match<'a>> {
    let found = marker.find_at(text, from);
    #[cfg(test)]
    super::work_tests::scanned(found.map_or(text.len(), |m| m.end()) - from);
    found
}

/// A private-key opening delimiter is sensitive even when the footer was cut off.
pub(super) fn contains_header(text: &str) -> bool {
    markers().0.is_match(text)
}

/// Mask from each first header through the next footer, or through EOF.
pub(super) fn redact(text: &str) -> Cow<'_, str> {
    let (begin, end) = markers();
    let mut output = String::new();
    let mut cursor = 0;
    while let Some(header) = next(begin, text, cursor) {
        output.push_str(&text[cursor..header.start()]);
        output.push_str(REDACTED);
        let Some(footer) = next(end, text, header.end()) else {
            return Cow::Owned(output);
        };
        cursor = footer.end();
    }
    if cursor > 0 {
        output.push_str(&text[cursor..]);
        Cow::Owned(output)
    } else {
        Cow::Borrowed(text)
    }
}
