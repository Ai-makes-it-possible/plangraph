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
        } else if let Some(next) = after_multiline_assignment(text, line) {
            text = next;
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

/// Skip a delimited value, or recover at the next declaration if its container is left open.
fn after_multiline_assignment<'a>(text: &'a str, line: &str) -> Option<&'a str> {
    let value = assignment_value(line)?;
    if !value.starts_with(['[', '{']) && !value.starts_with("\"\"\"") && !value.starts_with("'''") {
        return None;
    }
    let source = &text[line.len() - value.len()..];
    if let Some(suffix) = value_suffix(source.as_bytes()) {
        return Some(next_line(&source[source.len() - suffix.len()..]));
    }
    value
        .starts_with(['[', '{'])
        .then(|| recover_unclosed_container(next_line(text)))
}

fn assignment_value(line: &str) -> Option<&str> {
    line.match_indices('=').find_map(|(end, _)| {
        Key::parse(line[..end].trim())
            .ok()
            .map(|_| line[end + 1..].trim_start())
    })
}

fn next_line(text: &str) -> &str {
    text.split_once('\n').map_or("", |(_, rest)| rest)
}

fn recover_unclosed_container(mut text: &str) -> &str {
    while !text.is_empty() {
        let start = text.trim_start_matches([' ', '\t']);
        let line = start.split_once('\n').map_or(start, |(line, _)| line);
        if let Some(rest) = after_container_item(start) {
            text = rest;
        } else if start.starts_with('[')
            || work_places_key(line)
            || assignment_value(line).is_some()
        {
            return text;
        } else {
            text = next_line(text);
        }
    }
    text
}

/// A bracketed item followed by a comma can only be a value. A standalone bracketed
/// line can also be a header, so keep it inside the container only if it parses as a value.
fn after_container_item(text: &str) -> Option<&str> {
    if !text.starts_with(['[', '"', '\'']) {
        return None;
    }
    let suffix = value_suffix(text.as_bytes())?;
    let (item, rest) = text.split_at(text.len() - suffix.len());
    let end = rest.split_once('\n').map_or(rest, |(line, _)| line).trim();
    if end.starts_with(',')
        || ((end.is_empty() || end.starts_with('#'))
            && format!("item = {item}").parse::<toml::Table>().is_ok())
    {
        return Some(next_line(rest));
    }
    None
}

fn value_suffix(mut bytes: &[u8]) -> Option<&[u8]> {
    let mut closers = Vec::new();
    while let Some((&byte, mut tail)) = bytes.split_first() {
        match byte {
            b'[' => closers.push(b']'),
            b'{' => closers.push(b'}'),
            b']' | b'}' => {
                if closers.pop() != Some(byte) {
                    return None;
                }
            }
            b'"' | b'\'' => tail = string_suffix(bytes)?,
            b'#' => {
                tail = tail
                    .splitn(2, |byte| *byte == b'\n')
                    .nth(1)
                    .unwrap_or_default()
            }
            _ => {}
        }
        if closers.is_empty() {
            return Some(tail);
        }
        bytes = tail;
    }
    None
}

fn string_suffix(bytes: &[u8]) -> Option<&[u8]> {
    let quote = *bytes.first()?;
    let multiline = bytes.starts_with(&[quote; 3]);
    let mut rest = &bytes[if multiline { 3 } else { 1 }..];
    while let Some((&byte, tail)) = rest.split_first() {
        if !multiline && byte == b'\n' {
            return Some(rest);
        }
        if quote == b'"' && byte == b'\\' {
            rest = tail.get(1..)?;
            continue;
        }
        if byte == quote {
            if !multiline {
                return Some(tail);
            }
            if let Some(mut tail) = tail.strip_prefix(&[quote; 2]) {
                for _ in 0..2 {
                    tail = tail.strip_prefix(&[quote]).unwrap_or(tail);
                }
                return Some(tail);
            }
        }
        rest = tail;
    }
    None
}
