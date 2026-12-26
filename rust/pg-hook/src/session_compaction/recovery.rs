//! Bounded brief and Markdown state recovery for SessionStart after compaction.

use serde_json::Value;
use std::{
    fs,
    io::{self, Read},
    path::Path,
};

const READ_LIMIT: u64 = 64 * 1024;
// Leave room below 10,000 bytes for the JSON envelope, paths and notices.
const SECTION_LIMIT: usize = 3800;
const NAME_LIMIT: usize = 512;

/// Name both sources before adding available text, so truncation cannot hide either file.
pub(super) fn context(record: Option<&Value>) -> String {
    let Some(record) = record else {
        return "After compaction: launch record unavailable; cannot locate the brief or Now state file.".into();
    };
    let brief = record["prompt_file"].as_str();
    let state = record["state_file"].as_str();
    let mut text = format!(
        "After compaction, recover your open orders. Brief: {}. Now state: {}.",
        name(brief),
        name(state)
    );
    for (label, path) in [("Brief", brief), ("Now", state)] {
        let Some(path) = path else {
            text.push_str(&format!("\n{label} file missing from the launch record."));
            continue;
        };
        match read(path) {
            Ok((body, clipped)) => {
                let section = if label == "Now" {
                    now(&body)
                } else {
                    Some(body.as_str())
                };
                if let Some(section) = section {
                    let excerpt = bounded(section, SECTION_LIMIT);
                    text.push_str(&format!("\n\n{label}\n{excerpt}"));
                    if excerpt.len() < section.len() || clipped && body.ends_with(section) {
                        text.push_str("\n[truncated]");
                    }
                } else if clipped {
                    text.push_str("\nNow heading not found in the first 64 KiB [truncated]. Read the state file for the rest.");
                } else {
                    text.push_str("\nNow heading unavailable in the state file.");
                }
            }
            Err(error) => text.push_str(&format!(
                "\n{label} file unavailable: {}.",
                bounded(&error.to_string(), 256)
            )),
        }
    }
    text
}

/// Read a bounded UTF-8 prefix without waiting on a non-regular file.
fn read(path: &str) -> io::Result<(String, bool)> {
    let path = Path::new(path);
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(READ_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    let clipped = bytes.len() as u64 > READ_LIMIT;
    bytes.truncate(READ_LIMIT as usize);
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(error) if clipped && error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).map_err(io::Error::other)?
        }
        Err(error) => return Err(io::Error::other(error)),
    };
    Ok((text.to_owned(), clipped))
}

/// Locate the Now heading and stop at its next sibling or ancestor heading.
fn now(text: &str) -> Option<&str> {
    let mut offset = 0;
    let mut start = None;
    let mut fence = None;
    for line in text.split_inclusive('\n') {
        let heading = line.trim_start_matches(' ');
        let position = offset;
        offset += line.len();
        if line.len() - heading.len() > 3 {
            continue;
        }
        if let Some((mark, width)) = fence_marker(heading) {
            match fence {
                Some((open, minimum))
                    if mark == open && width >= minimum && heading[width..].trim().is_empty() =>
                {
                    fence = None;
                }
                None => fence = Some((mark, width)),
                _ => {}
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        let depth = heading.bytes().take_while(|&byte| byte == b'#').count();
        if (1..=6).contains(&depth) && heading[depth..].starts_with(char::is_whitespace) {
            if let Some((start, level)) = start {
                if depth <= level {
                    return Some(&text[start..position]);
                }
            } else if heading[depth..].trim().trim_end_matches('#').trim_end() == "Now" {
                start = Some((offset, depth));
            }
        }
    }
    start.map(|(start, _)| &text[start..])
}

/// Recognize a Markdown fence opener or possible closer.
fn fence_marker(line: &str) -> Option<(u8, usize)> {
    let mark = *line
        .as_bytes()
        .first()
        .filter(|&&byte| matches!(byte, b'`' | b'~'))?;
    let width = line.bytes().take_while(|&byte| byte == mark).count();
    (width >= 3).then_some((mark, width))
}

/// Shorten text at a character boundary within its JSON string byte budget.
fn bounded(text: &str, mut limit: usize) -> &str {
    for (offset, ch) in text.char_indices() {
        let size = match ch {
            '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
            '\0'..='\u{1f}' => 6,
            _ => ch.len_utf8(),
        };
        let Some(remaining) = limit.checked_sub(size) else {
            return &text[..offset];
        };
        limit = remaining;
    }
    text
}

/// Show a bounded path or the missing field.
fn name(path: Option<&str>) -> String {
    let Some(path) = path else {
        return "(not configured)".into();
    };
    let display = format!("{path:?}");
    let excerpt = bounded(&display, NAME_LIMIT);
    if excerpt.len() < display.len() {
        format!("{excerpt}…\"")
    } else {
        display
    }
}
