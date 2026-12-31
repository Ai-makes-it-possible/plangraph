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
    if has_landed_open_question(&spec) || specs::open_approvals(&parsed) {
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

/// Scan the Markdown block tree for unresolved questions in the landed packet.
fn has_landed_open_question(spec: &str) -> bool {
    let mut parser = tree_sitter::Parser::new();
    if parser
        .set_language(&tree_sitter_md::LANGUAGE.into())
        .is_err()
    {
        return true;
    }
    let Some(tree) = parser.parse(spec, None) else {
        return true;
    };
    let mut marks = Vec::new();
    if scan_landed_questions(tree.root_node(), spec, Some(&mut marks)) {
        return true;
    }
    if marks.is_empty() {
        return scan_landed_questions(tree.root_node(), spec, None);
    }

    // The grammar can split a bullet paragraph at a non-interrupting ordinal.
    // Mask the period for block parsing only. Keep the landed text and any hold
    // from the first tree.
    let mut block_input = spec.to_owned();
    for mark in marks {
        block_input.replace_range(mark..mark + 1, ":");
    }
    parser
        .parse(&block_input, None)
        .is_none_or(|tree| scan_landed_questions(tree.root_node(), spec, None))
}

/// Apply the landed question policy to one block tree. A question heading that the plain
/// line reading sees must be a visited heading or lie in a block proven closed, or it holds.
fn scan_landed_questions(
    root: tree_sitter::Node<'_>,
    spec: &str,
    continuation_marks: Option<&mut Vec<usize>>,
) -> bool {
    // The first reading is only a probe for ordinals; the unmasked tree may hide a heading.
    let strict = continuation_marks.is_none();
    let mut accounted = Vec::new();
    root.has_error()
        || walk_questions(root, spec, continuation_marks, &mut accounted)
        || strict
            && spec.lines().enumerate().any(|(row, line)| {
                let line = line.trim_start();
                let title = line.trim_start_matches('#');
                let depth = line.len() - title.len();
                (1..=6).contains(&depth)
                    && (title.is_empty() || title.starts_with(char::is_whitespace))
                    && specs::is_question_title(title)
                    && !accounted.contains(&row)
            })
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

/// Walk the block tree, collecting the rows of visited headings and of closed code or comments.
fn walk_questions<'a>(
    root: tree_sitter::Node<'_>,
    spec: &'a str,
    mut continuation_marks: Option<&mut Vec<usize>>,
    accounted: &mut Vec<usize>,
) -> bool {
    let mut scan = specs::OpenQuestions::default();
    let mut item_headings = Vec::<Option<usize>>::new();
    // Link definitions alone answer a question; beside other text they are skipped.
    let mut definitions = Vec::<&'a str>::new();
    let mut texted = false;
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
                accounted.push(node.start_position().row);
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
                    return true;
                }
                false
            }
            "paragraph" => {
                if let Some(marks) = continuation_marks.as_deref_mut() {
                    marks.extend(ordered_continuation_mark(node, spec));
                }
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
                let delimiters = node
                    .children(&mut node.walk())
                    .filter(|child| child.kind() == "fenced_code_block_delimiter")
                    .count();
                // A fence in a list item also ends where a later block outdents.
                let in_item = node.parent().is_some_and(|p| p.kind() == "list_item")
                    && node.end_byte() < spec.trim_end().len();
                if (kind == "fenced_code_block" && (delimiters >= 2 || in_item))
                    || (kind == "html_block" && text.starts_with("<!--") && text.ends_with("-->"))
                {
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
                        return true;
                    }
                }
            }
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                settle(&mut scan, &mut definitions, &mut texted);
                return scan.held();
            }
        }
    }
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

/// Find a column-zero ordinal other than `1.` directly after a top-level bullet paragraph.
fn ordered_continuation_mark(paragraph: tree_sitter::Node<'_>, spec: &str) -> Option<usize> {
    let item = paragraph.parent()?;
    if item.kind() != "list_item"
        || item.start_position().column != 0
        || !matches!(spec.as_bytes()[item.start_byte()], b'-' | b'+' | b'*')
    {
        return None;
    }
    let end = paragraph.start_byte() + spec[paragraph.byte_range()].trim_end().len();
    let (line_tail, next) = spec[end..].split_once('\n')?;
    let digits = next.bytes().take_while(u8::is_ascii_digit).count();
    (matches!(
        next.as_bytes().get(digits..digits + 2),
        Some([b'.' | b')', b' ' | b'\t'])
    ) && (1..=9).contains(&digits)
        && next[..digits].trim_start_matches('0') != "1")
        .then_some(end + line_tail.len() + 1 + digits)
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
