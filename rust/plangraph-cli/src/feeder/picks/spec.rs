//! Verify and pin the landed spec packet for a feeder pick.

use super::super::specs;
use crate::spec::prerequisite_git::Inventory;
use pg_worker_core::run::chain_record_pick::{content_digest, Spec};
use serde_json::{json, Value};
use std::path::Path;

#[cfg(test)]
mod tests;

/// Verify the admitted spec matches the landed packet before sealing its contents.
pub(super) fn pin(
    repo: &Path,
    tree: &Inventory,
    commit: String,
    row: &Value,
    files: Option<&[String]>,
    risk_tags: &[Value],
) -> Result<Spec, &'static str> {
    let stem = row["key"]
        .as_str()
        .and_then(specs::spec_stem)
        .ok_or("item_changed")?;
    let project = row["project"].as_str().ok_or("item_changed")?;
    if row["key"]
        .as_str()
        .and_then(|key| key.split_once(':'))
        .map(|(owner, _)| owner)
        != Some(project)
    {
        return Err("item_changed");
    }
    let [spec, tsv, card] = tree.packet_blobs(&stem).map_err(|_| "spec_not_on_main")?;
    crate::spec::validate_packet(&stem, Some(project), &spec, &tsv, &card, false)
        .map_err(|_| "spec_packet_invalid")?;
    let path = format!("docs/specs/{stem}.md");
    let card_path = format!("docs/specs/{stem}.card.yaml");
    for (relative, landed) in [(&path, &spec), (&card_path, &card)] {
        let local = repo.join(relative);
        if !local.symlink_metadata().is_ok_and(|meta| meta.is_file())
            || !std::fs::read_to_string(local).is_ok_and(|content| content == *landed)
        {
            return Err("spec_not_on_main");
        }
    }
    let parsed = pg_worker_core::test_postgres::parse_card(&card).map_err(|_| "item_changed")?;
    if let Some(line) = landed_open_question(&spec) {
        eprintln!("feeder: {path}:{line}: open question not answered or not accounted for");
        return Err("waits_for_owner");
    }
    if specs::open_approvals(&parsed) {
        return Err("waits_for_owner");
    }
    // A recheck without the admitted files relies on the sealed digest of this very card.
    let write_set = specs::card_write_set(&parsed, &stem).map_err(|_| "item_changed")?;
    if files.is_some_and(|files| write_set != files) {
        return Err("item_changed");
    }
    let entry = parsed
        .as_mapping_get("cards")
        .and_then(|cards| cards.as_mapping_get(&stem))
        .ok_or("item_changed")?;
    let card_tags = entry
        .as_mapping_get("risk_tags")
        .map(|tags| tags.as_sequence().ok_or("item_risk_unreadable"))
        .transpose()?;
    let tags = card_tags
        .into_iter()
        .flatten()
        .map(saphyr::Yaml::as_str)
        .chain(risk_tags.iter().map(Value::as_str));
    for tag in tags {
        match tag.ok_or("item_risk_unreadable")? {
            "secret" | "secrets" | "credentials" => return Err("touches_secrets"),
            "auth" | "access" | "public-contract" => return Err("touches_access"),
            "network" => return Err("touches_network"),
            "permissions" => return Err("touches_permissions"),
            "money" | "live-step" => return Err("waits_for_owner"),
            _ => {}
        }
    }
    for token in write_set
        .iter()
        .flat_map(|path| path.split(|c: char| !c.is_ascii_alphanumeric()))
    {
        match token {
            "secret" | "secrets" | "credentials" => return Err("touches_secrets"),
            "auth" | "authz" | "access" => return Err("touches_access"),
            "network" | "firewall" => return Err("touches_network"),
            "permission" | "permissions" | "sudoers" => return Err("touches_permissions"),
            _ => {}
        }
    }
    if write_set
        .iter()
        .any(|path| crate::paths::paths_overlap(path, ".github/workflows"))
    {
        return Err("waits_for_owner");
    }
    let digest = content_digest(json!({(path.clone()):spec, (card_path):card,
        (format!("docs/specs/{stem}.tree.tsv")):tsv}));
    Ok(Spec {
        path,
        digest,
        commit,
    })
}

/// The 1-based line of a landed question the packet leaves open or may hide, if any.
///
/// The rule reads raw lines only and is closed. Every line that main would read as a question
/// heading, and every line another reader could (any indent, quote or list marker, setext, any
/// number of `#`), holds the pick. Two cases pass. The line stands in a fence that is certain
/// code (see `code_rows`). Or its section, from the heading to the next heading of the same or
/// a higher level, or to the end, holds exactly one nonblank line and that line says `none`.
/// Anything else holds: a false hold costs one line in a spec, a miss starts a writer on an
/// open question.
fn landed_open_question(spec: &str) -> Option<usize> {
    let lines: Vec<&str> = spec.lines().collect();
    let code = code_rows(&lines);
    question_rows(&lines)
        .into_iter()
        .find(|&(row, level)| !code[row] && !plainly_none(&lines, row, level))
        .map(|(row, _)| row + 1)
}

/// Whether the lines under a question heading are one `none` answer and nothing else.
///
/// The section ends at the next column-zero heading of the same or a higher level. Every other
/// nonblank line belongs to it, whatever it looks like. A setext heading (level 0) never passes.
fn plainly_none(lines: &[&str], row: usize, level: usize) -> bool {
    if level == 0 {
        return false;
    }
    let mut answers = lines[row + 1..]
        .iter()
        .take_while(|line| !heading_level(line).is_some_and(|ends| ends <= level))
        .map(|line| line.trim_start_matches(['-', '*', ' ']).trim())
        .filter(|line| !line.is_empty());
    answers.next().is_some_and(specs::says_none) && answers.next().is_none()
}

/// The level of a column-zero heading line, as main reads it: any run of `#` and then a
/// space, a tab or the end of the line.
fn heading_level(line: &str) -> Option<usize> {
    let title = line.trim_start_matches('#');
    let level = line.len() - title.len();
    (level > 0 && (title.is_empty() || title.starts_with(char::is_whitespace))).then_some(level)
}

/// Rows where a question heading may start, with the heading level (0 for a setext heading).
/// Read from the raw text: ATX or setext, behind any indent, quote or list marker.
fn question_rows(lines: &[&str]) -> Vec<(usize, usize)> {
    let stripped: Vec<&str> = lines.iter().map(|line| strip_prefix(line)).collect();
    (0..lines.len())
        .filter_map(|row| {
            if let Some(level) = heading_level(lines[row]) {
                let title = lines[row].trim_start_matches('#');
                return specs::is_question_title(title).then_some((row, level));
            }
            let line = stripped[row];
            if let Some(level) = heading_level(line) {
                let title = line.trim_start_matches('#');
                return specs::is_question_title(title).then_some((row, level));
            }
            // A setext heading: an underline closes the paragraph that starts at this line.
            let underlined = stripped[row + 1..]
                .iter()
                .map(|next| next.trim())
                .take_while(|next| !next.is_empty())
                .any(|next| next.chars().all(|c| c == '=' || c == '-'));
            (specs::is_question_title(line) && underlined).then_some((row, 0))
        })
        .collect()
}

/// A line without the indent, quote marks and list markers that may precede a heading.
fn strip_prefix(line: &str) -> &str {
    let mut rest = line;
    loop {
        let trimmed = rest.trim_start_matches([' ', '\t', '>']);
        let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
        let marker = if matches!(trimmed.as_bytes().first(), Some(b'-' | b'+' | b'*')) {
            1
        } else if digits > 0 && matches!(trimmed.as_bytes().get(digits), Some(b'.' | b')')) {
            digits + 1
        } else {
            return trimmed;
        };
        match trimmed[marker..].strip_prefix([' ', '\t']) {
            Some(after) => rest = after,
            None => return trimmed,
        }
    }
}

/// Rows that are certain code: the lines of a closed top-level fence.
///
/// A fence counts only if its opening line starts at column zero directly after a blank line
/// (or opens the text), a later line closes it, and no line before it carries any other fence
/// mark, in a list, a quote or an indent, or opens a fence nothing closes. Such a line could
/// swallow the opening line or turn the fence into something else, so after it nothing is
/// code. The closing line is the first one that closes the fence by the usual rule.
fn code_rows(lines: &[&str]) -> Vec<bool> {
    let mut code = vec![false; lines.len()];
    let mut clear = true;
    let mut row = 0;
    while row < lines.len() {
        let line = lines[row];
        let after_blank = row == 0 || lines[row - 1].trim().is_empty();
        match fence_opening(line) {
            Some((mark, length)) if clear && after_blank => {
                let close = (row + 1..lines.len()).find(|&n| fence_closes(lines[n], mark, length));
                if let Some(close) = close {
                    code[row..=close].fill(true);
                    row = close + 1;
                    continue;
                }
                clear = false;
            }
            _ if fence_mark(strip_prefix(line)).is_some() => clear = false,
            _ => {}
        }
        row += 1;
    }
    code
}

/// The mark and run length of a line that starts a fence at column zero.
fn fence_opening(line: &str) -> Option<(u8, usize)> {
    let (mark, length) = fence_mark(line)?;
    (mark != b'`' || !line[length..].contains('`')).then_some((mark, length))
}

/// The mark and run length when a line starts with three or more backticks or tildes.
fn fence_mark(line: &str) -> Option<(u8, usize)> {
    let mark = *line
        .as_bytes()
        .first()
        .filter(|b| matches!(b, b'`' | b'~'))?;
    let length = line.bytes().take_while(|b| *b == mark).count();
    (length >= 3).then_some((mark, length))
}

/// Whether a line closes a fence: up to three spaces, a run of the mark at least as long as
/// the opening run, and nothing else.
fn fence_closes(line: &str, mark: u8, length: usize) -> bool {
    let tail = line.trim_start_matches(' ');
    line.len() - tail.len() <= 3
        && tail.bytes().take_while(|b| *b == mark).count() >= length
        && tail.trim_start_matches(mark as char).trim().is_empty()
}
