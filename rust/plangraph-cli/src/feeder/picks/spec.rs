//! Verify and pin the landed spec packet for a feeder pick.

use super::super::specs;
use crate::spec::prerequisite_git::Inventory;
use pg_worker_core::run::chain_record_pick::{content_digest, Spec};
use serde_json::{json, Value};
use std::{path::Path, sync::LazyLock};

#[cfg(test)]
mod tests;

/// Verify the admitted spec matches the landed packet before sealing its contents.
pub(super) fn pin(
    repo: &Path,
    tree: &Inventory,
    commit: String,
    row: &Value,
    files: &[String],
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
    if specs::has_open_question(&question_blocks(&spec)) || specs::open_approvals(&parsed) {
        return Err("waits_for_owner");
    }
    if specs::card_write_set(&parsed, &stem).map_err(|_| "item_changed")? != files {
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
    for token in files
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
    if files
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

struct QuestionListItem {
    indent: usize,
    marker: char,
    shallowest_heading: Option<usize>,
}

/// Normalize the landed packet's headings for the shared open-question policy.
fn question_blocks(spec: &str) -> String {
    static ITEM: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^(?:[-+*]|[0-9]{1,9}[.)])(?:[ \t]|$)").unwrap());
    static BREAK: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^(?:-(?:[ \t]*-){2,}|\*(?:[ \t]*\*){2,}|_(?:[ \t]*_){2,})$").unwrap()
    });
    static BLOCK: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^(?:>|#{1,6}(?:[ \t]|$)|~{3,}|`{3,}[^`]*$)").unwrap());
    // A URI or email autolink can start a paragraph and have text after it.
    static AUTOLINK: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"^<(?:[A-Za-z][A-Za-z0-9+.-]{1,31}:[^<>\x00-\x20\x7f]*|",
            r"[A-Za-z0-9.!#$%&'*+/=?^_`{|}~-]+@",
            r"[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?",
            r"(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*)>"
        ))
        .unwrap()
    });
    let mut output = String::with_capacity(spec.len());
    let mut paragraph: Option<(usize, bool)> = None;
    let mut fence = None;
    let mut lists: Vec<QuestionListItem> = Vec::new();
    let mut trust_fences = true;
    let mut previous_blank = false;
    for raw in spec.lines() {
        let (mut column, mut line) = block_indent(raw, 0);
        let after_blank = std::mem::replace(&mut previous_blank, line.is_empty());
        if let Some((delimiter, minimum, container)) = fence {
            if line.is_empty() || column >= container {
                let rest = line.trim_start_matches(delimiter);
                if column < container + 4 && line.len() - rest.len() >= minimum && rest.is_empty() {
                    fence = None;
                }
                continue;
            }
            fence = None; // A nonblank outdent ends the list's fence before this line.
        }
        let remaining = lists.partition_point(|item| column >= item.indent);
        if !line.is_empty() && remaining < lists.len() {
            let parent = lists[..remaining].last().map_or(0, |item| item.indent);
            let item_interrupts = ITEM.find(line).is_some_and(|item| {
                let marker = item.as_str().trim_end();
                marker.ends_with(lists[remaining].marker)
                    || list_interrupts_paragraph(marker, &line[item.end()..])
            });
            let block_interrupts = BLOCK.is_match(line)
                || BREAK.is_match(line)
                || (line.starts_with('<') && !AUTOLINK.is_match(line))
                || item_interrupts;
            // A paragraph can continue past a list outdent without ending the item.
            if paragraph.is_some_and(|(_, table)| !table)
                && (column >= parent + 4 || !block_interrupts)
            {
                output.push(' ');
                output.push_str(line);
                output.push('\n');
                continue;
            }
            // Close only headings in the departing items, at a depth that
            // leaves an enclosing question section open.
            if let Some(depth) = lists[remaining..]
                .iter()
                .filter_map(|item| item.shallowest_heading)
                .min()
                .filter(|_| after_blank && trust_fences)
            {
                output.push_str(&"#".repeat(depth));
                output.push('\n');
            }
            lists.truncate(remaining);
            paragraph = None;
        }
        let mut container = lists.last().map_or(0, |item| item.indent);
        while column < container + 4 && !BREAK.is_match(line) {
            let Some(item) = ITEM.find(line) else { break };
            let marker = item.as_str().trim_end();
            let marker_end = column + marker.len();
            let (next, content) = block_indent(&line[marker.len()..], marker_end);
            // Empty items and ordered starts other than 1 cannot interrupt a paragraph.
            if paragraph.is_some() && !list_interrupts_paragraph(marker, content) {
                break;
            }
            container = if content.is_empty() || next > marker_end + 4 {
                marker_end + 1
            } else {
                next
            };
            lists.push(QuestionListItem {
                indent: container,
                marker: marker.chars().last().unwrap(),
                shallowest_heading: None,
            });
            paragraph = None;
            column = next;
            line = content;
        }

        let indented = column >= container + 4;
        let marker = line.chars().next();
        let rest = marker.map_or(line, |c| line.trim_start_matches(c));
        let width = line.len() - rest.len();
        let opening = marker.filter(|&c| {
            trust_fences
                && !indented
                && width >= 3
                && matches!(c, '`' | '~')
                && (c == '~' || !rest.contains('`'))
        });
        let atx = marker == Some('#') && (rest.is_empty() || rest.starts_with([' ', '\t']));
        if opening.is_some() || (indented && !line.is_empty()) {
            paragraph = None;
            output.push_str("code block\n");
            fence = opening.map(|delimiter| (delimiter, width, container));
        } else if let Some((start, _)) = paragraph.filter(|&(_, table)| {
            !indented && matches!(marker, Some('=' | '-')) && rest.is_empty() && !table
        }) {
            let title = output.split_off(start);
            paragraph = None;
            if !lists.is_empty() {
                // Keep a list title in the surrounding section's answer.
                output.push_str(&title);
            }
            let level = if marker == Some('=') { 1 } else { 2 };
            output.push_str(&list_heading_prefix(&mut lists, level));
            output.push_str(if level == 1 { "# " } else { "## " });
            output.push_str(&title.split_whitespace().collect::<Vec<_>>().join(" "));
            output.push('\n');
        } else {
            // Raw HTML can change block boundaries. Keep scanning heading-shaped lines
            // conservatively after a possible HTML block.
            let starts_with_angle = line.starts_with('<');
            let autolink = starts_with_angle && AUTOLINK.is_match(line);
            trust_fences &= !starts_with_angle || autolink;
            if atx && !lists.is_empty() {
                // Keep the title as answer text before marking the deeper heading.
                output.push_str("- ");
                output.push_str(line);
                output.push('\n');
                output.push_str(&list_heading_prefix(&mut lists, width));
            }
            paragraph = (!line.is_empty()
                && !line.starts_with(['#', '>'])
                && (!starts_with_angle || autolink && !lists.is_empty())
                && !BREAK.is_match(line))
            .then(|| {
                let (start, table) = paragraph.unwrap_or((output.len(), false));
                (start, table || pipe_table_delimiter(line))
            });
            output.push_str(line);
            output.push('\n');
        }
    }
    output
}

/// Project a list heading and remember the shallowest depth its item can open.
fn list_heading_prefix(lists: &mut [QuestionListItem], level: usize) -> String {
    let offset = 6 * lists.len();
    if let Some(item) = lists.last_mut() {
        let depth = offset + level;
        item.shallowest_heading = Some(item.shallowest_heading.map_or(depth, |old| old.min(depth)));
    }
    "#".repeat(offset)
}

/// Whether a list marker can start a new list inside an open paragraph.
fn list_interrupts_paragraph(marker: &str, content: &str) -> bool {
    !content.trim_matches([' ', '\t']).is_empty()
        && (!marker.starts_with(|c: char| c.is_ascii_digit()) || matches!(marker, "1." | "1)"))
}

/// Recognize the pipe-separated alignment row of a GFM table.
fn pipe_table_delimiter(line: &str) -> bool {
    let line = line.trim_matches([' ', '\t']);
    if !line.contains('|') {
        return false;
    }
    let cells = line.strip_prefix('|').unwrap_or(line);
    let cells = cells.strip_suffix('|').unwrap_or(cells);
    cells.split('|').all(|cell| {
        let cell = cell.trim_matches([' ', '\t']);
        let dashes = cell.strip_prefix(':').unwrap_or(cell);
        let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
        !dashes.is_empty() && dashes.bytes().all(|byte| byte == b'-')
    })
}

/// Count indentation in columns, including Markdown's four-column tab stops.
fn block_indent(line: &str, column: usize) -> (usize, &str) {
    let text = line.trim_start_matches([' ', '\t']);
    let width = line.len() - text.len();
    let column = line[..width]
        .bytes()
        .fold(column, |column, byte| match byte {
            b'\t' => (column + 4) & !3,
            _ => column + 1,
        });
    (column, text.trim_end_matches([' ', '\t']))
}
