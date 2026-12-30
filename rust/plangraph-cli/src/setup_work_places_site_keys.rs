//! Recognize top-level work-place keys when the site file fails TOML parsing.
use toml_edit::Key;

pub(super) fn declares_work_places(mut text: &str) -> bool {
    let mut at_root = true;
    while !text.is_empty() {
        let (line, rest) = text.split_once('\n').unwrap_or((text, ""));
        let start = line.trim_start();
        if let Some(header) = start.strip_prefix('[') {
            if work_places_key(header.strip_prefix('[').unwrap_or(header).trim_start()) {
                return true;
            }
            at_root = false;
        } else if at_root && work_places_key(start) {
            return true;
        } else if let Some(end) = multiline_assignment_end(text, line) {
            text = &text[end..];
            continue;
        }
        text = rest;
    }
    false
}

/// Read the first key independently of a damaged dotted key, bracket, or assignment.
fn work_places_key(text: &str) -> bool {
    let bare = |text: &str| {
        text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-')))
            .next()
            == Some("work_places")
    };
    let Some(quote) = text.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
        return bare(text);
    };
    let quoted = &text[1..];
    quoted
        .match_indices(quote)
        .find_map(|(end, _)| text[..end + 2].parse::<Key>().ok())
        // Recover a recognizable key even when its closing quote is missing.
        .map_or_else(|| bare(quoted), |key| key.get() == "work_places")
}

/// Skip complete multiline values so their contents cannot be mistaken for table headers.
fn multiline_assignment_end(text: &str, line: &str) -> Option<usize> {
    let value = line.match_indices('=').find_map(|(end, _)| {
        Key::parse(line[..end].trim())
            .ok()
            .map(|_| line[end + 1..].trim_start())
    })?;
    let closing = [("[", "]"), ("{", "}"), ("\"\"\"", "\"\"\""), ("'''", "'''")]
        .into_iter()
        .find_map(|(opening, closing)| value.starts_with(opening).then_some(closing))?;
    if line.parse::<toml::Table>().is_ok() {
        return None;
    }
    let mut end = line.len() + 1;
    for continuation in text.get(end..)?.split_inclusive('\n') {
        end += continuation.len();
        if continuation.contains(closing) && text[..end].parse::<toml::Table>().is_ok() {
            return Some(end);
        }
    }
    None
}
