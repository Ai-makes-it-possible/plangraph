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
    if let Some(line) = landed_open_question(&spec) {
        eprintln!("feeder: {path}:{line}: open question not answered or not accounted for");
        return Err("waits_for_owner");
    }
    if specs::open_approvals(&parsed) {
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

/// The 1-based line of a landed question the packet leaves open or may hide, if any.
///
/// Two readings must agree. The block tree judges every heading it visits; a plain line
/// reading then finds every question heading in any form and any indent. A heading the plain
/// reading finds is safe only if the tree visited it, or it lies in a fenced code block that
/// the tree shows closed at the top level and that opens and closes at column zero. Anything
/// else holds: a false hold costs one line in a spec, a miss starts a writer on an open question.
fn landed_open_question(spec: &str) -> Option<usize> {
    let mut parser = tree_sitter::Parser::new();
    if parser
        .set_language(&tree_sitter_md::LANGUAGE.into())
        .is_err()
    {
        return Some(1);
    }
    let Some(tree) = parser.parse(spec, None) else {
        return Some(1);
    };
    let root = tree.root_node();
    if root.has_error() {
        return Some(1);
    }
    let mut accounted = Vec::new();
    if let Some(row) = walk_questions(root, spec, &mut accounted) {
        return Some(row + 1);
    }
    question_rows(spec)
        .find(|row| !accounted.contains(row) && !plainly_none(spec, *row))
        .map(|row| row + 1)
}

/// Whether the plain lines after a heading row hold nothing but `none` before the next heading.
fn plainly_none(spec: &str, row: usize) -> bool {
    let mut answers = spec
        .lines()
        .skip(row + 1)
        .map(strip_prefix)
        .filter(|line| !line.trim().is_empty())
        .take_while(|line| !line.starts_with('#'));
    answers.next().is_some_and(specs::says_none) && answers.next().is_none()
}

/// Rows where a question heading may start, read from the raw text: ATX or setext, behind any
/// indent, quote or list marker, inside or outside a fence.
fn question_rows(spec: &str) -> impl Iterator<Item = usize> + '_ {
    let lines: Vec<&str> = spec.lines().map(strip_prefix).collect();
    (0..lines.len()).filter(move |&row| {
        let line = lines[row];
        let hashes = line.bytes().take_while(|b| *b == b'#').count();
        let title = &line[hashes..];
        if (1..=6).contains(&hashes) && (title.is_empty() || title.starts_with(char::is_whitespace))
        {
            return specs::is_question_title(title);
        }
        let underline = lines.get(row + 1).copied().unwrap_or_default().trim();
        specs::is_question_title(line)
            && !underline.is_empty()
            && underline.chars().all(|c| c == '=' || c == '-')
    })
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

/// Rows a block covers, without the row its trailing newline ends on.
fn block_rows(node: tree_sitter::Node<'_>) -> std::ops::RangeInclusive<usize> {
    let (start, end) = (node.start_position(), node.end_position());
    let last = if end.column == 0 {
        end.row.saturating_sub(1)
    } else {
        end.row
    };
    start.row..=last.max(start.row)
}

/// Walk the block tree. Returns the row of the question section that holds the pick, and
/// collects the rows of visited headings and of fences the plain text confirms as code.
fn walk_questions<'a>(
    root: tree_sitter::Node<'_>,
    spec: &'a str,
    accounted: &mut Vec<usize>,
) -> Option<usize> {
    let mut scan = specs::OpenQuestions::default();
    let mut item_headings = Vec::<Option<usize>>::new();
    // Link definitions alone answer a question; beside other text they are skipped.
    let mut definitions = Vec::<&'a str>::new();
    let mut texted = false;
    let mut question_row = 0;
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        let descend = match node.kind() {
            "document" | "section" | "list" => true,
            "list_item" => {
                item_headings.push(None);
                true
            }
            "atx_heading" | "setext_heading" => {
                let (level, title) = heading(node, spec);
                accounted.extend(block_rows(node));
                if specs::is_question_title(&title) {
                    question_row = node.start_position().row;
                }
                if node.kind() == "setext_heading" {
                    // A paragraph above a divider is still answer text for an open question.
                    let content = node.child_by_field_name("heading_content");
                    for line in content.map_or("", |c| &spec[c.byte_range()]).lines() {
                        scan.text(line);
                        texted = true;
                    }
                }
                settle(&mut scan, &mut definitions, &mut texted);
                // Each item's headings sit below every heading in its parent.
                let depth = 6 * item_headings.len() + level;
                if let Some(shallowest) = item_headings.last_mut() {
                    *shallowest = Some(shallowest.map_or(depth, |old| old.min(depth)));
                }
                if scan.heading(depth, &title, !item_headings.is_empty()) {
                    return Some(question_row);
                }
                false
            }
            "paragraph" => {
                for line in spec[node.byte_range()].lines() {
                    scan.text(line);
                    texted = true;
                }
                false
            }
            "link_reference_definition" => {
                definitions.push(&spec[node.byte_range()]);
                false
            }
            "block_continuation" | "thematic_break" => false,
            kind if !node.is_named() || kind.starts_with("list_marker_") => false,
            kind => {
                let text = spec[node.byte_range()].trim();
                if kind == "fenced_code_block" && confirmed_fence(node, spec) {
                    accounted.extend(block_rows(node));
                }
                // Opaque blocks count as substantive text inside a question section.
                if !text.is_empty() {
                    scan.text("Markdown block");
                    texted = true;
                }
                false
            }
        };
        if descend && cursor.goto_first_child() {
            continue;
        }

        loop {
            // Close a heading scoped to a list item before visiting its sibling.
            if cursor.node().kind() == "list_item" {
                if let Some(depth) = item_headings.pop().flatten() {
                    settle(&mut scan, &mut definitions, &mut texted);
                    // An item whose question heading holds no answer leaves the question
                    // to whatever follows the item.
                    if scan.open_and_empty() || scan.heading(depth, "", false) {
                        return Some(question_row);
                    }
                }
            }
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                settle(&mut scan, &mut definitions, &mut texted);
                return scan.held().then_some(question_row);
            }
        }
    }
}

/// Whether the plain text confirms that a fenced block hides its lines as code.
///
/// The opening line carries a run of three or more backticks or tildes and the closing line a
/// run of the same character at least as long; a fence inside a list item may instead end with
/// its item. Every line inside must sit at least as deep as the opening mark, unless the block
/// stands at the top level after a line that is not a list line, where a lower indent cannot
/// come from a list the tree nested wrongly.
fn confirmed_fence(node: tree_sitter::Node<'_>, spec: &str) -> bool {
    let rows = block_rows(node);
    let lines: Vec<&str> = spec.lines().collect();
    let (Some(open), Some(close)) = (lines.get(*rows.start()), lines.get(*rows.end())) else {
        return false;
    };
    let mark_text = strip_prefix(open);
    let depth = open.len() - mark_text.len();
    let mark = match mark_text.bytes().next() {
        Some(b'`') => b'`',
        Some(b'~') => b'~',
        _ => return false,
    };
    let length = mark_text.bytes().take_while(|b| *b == mark).count();
    let tail = close.trim_start_matches(' ');
    let closing = tail.bytes().take_while(|b| *b == mark).count();
    let closed = rows.start() < rows.end()
        && closing >= length
        && tail[closing..].trim().is_empty()
        && close.len() - tail.len() <= 3 + depth;
    let in_item = std::iter::successors(node.parent(), |n| n.parent())
        .any(|ancestor| ancestor.kind() == "list_item");
    let top = node
        .parent()
        .is_some_and(|parent| matches!(parent.kind(), "document" | "section"));
    if length < 3 || !(closed || in_item) || !(top || in_item) {
        return false;
    }
    let before = lines[..*rows.start()]
        .iter()
        .rev()
        .find(|line| !line.trim().is_empty());
    let plain =
        top && before.is_none_or(|line| strip_prefix(line) == *line && !line.starts_with(' '));
    plain
        || lines[*rows.start() + 1..*rows.end()]
            .iter()
            .all(|line| line.trim().is_empty() || line.len() - line.trim_start().len() >= depth)
}

/// Count link definitions as the answer when no other text came before the next heading.
fn settle<'a>(
    scan: &mut specs::OpenQuestions<'a>,
    definitions: &mut Vec<&'a str>,
    texted: &mut bool,
) {
    if !*texted {
        definitions.drain(..).for_each(|line| scan.text(line));
    }
    definitions.clear();
    *texted = false;
}

/// Read the level and title of a block already classified as a heading.
fn heading(node: tree_sitter::Node<'_>, spec: &str) -> (usize, String) {
    let block = &spec[node.byte_range()];
    let level = if node.kind() == "atx_heading" {
        block
            .trim_start()
            .bytes()
            .take_while(|b| *b == b'#')
            .count()
    } else {
        let underline = block.trim_end().lines().last().unwrap_or_default();
        if underline.trim_start().starts_with('=') {
            1
        } else {
            2
        }
    };
    let title = node
        .child_by_field_name("heading_content")
        .map_or("", |content| &spec[content.byte_range()]);
    (
        level,
        title.split_whitespace().collect::<Vec<_>>().join(" "),
    )
}
