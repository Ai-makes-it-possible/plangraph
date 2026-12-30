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
        return false;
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

/// Apply the landed question policy to one block tree.
fn scan_landed_questions(
    root: tree_sitter::Node<'_>,
    spec: &str,
    mut continuation_marks: Option<&mut Vec<usize>>,
) -> bool {
    if root.has_error() {
        return true;
    }

    let mut scan = specs::OpenQuestions::default();
    let mut item_headings = Vec::<Option<usize>>::new();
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
                // Each item's headings sit below every heading in its parent.
                let depth = 6 * item_headings.len() + level;
                if let Some(shallowest) = item_headings.last_mut() {
                    *shallowest = Some(shallowest.map_or(depth, |old| old.min(depth)));
                }
                if scan.heading(depth, &title, !item_headings.is_empty()) {
                    break;
                }
                false
            }
            "paragraph" => {
                if let Some(marks) = continuation_marks.as_deref_mut() {
                    marks.extend(ordered_continuation_mark(node, spec));
                }
                for line in spec[node.byte_range()].lines() {
                    scan.text(line);
                }
                false
            }
            "block_continuation" | "link_reference_definition" | "thematic_break" => false,
            kind if !node.is_named() || kind.starts_with("list_marker_") => false,
            _ => {
                // Opaque blocks count as substantive text inside a question section.
                if !spec[node.byte_range()].trim().is_empty() {
                    scan.text("Markdown block");
                }
                false
            }
        };
        if descend && cursor.goto_first_child() {
            continue;
        }

        loop {
            // Close a heading scoped to a list item before visiting its sibling.
            if cursor.node().kind() == "list_item"
                && item_headings
                    .pop()
                    .flatten()
                    .is_some_and(|depth| scan.heading(depth, "", false))
            {
                return true;
            }
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return scan.held();
            }
        }
    }
    true
}

/// Find a column-zero `2.`–`9.` marker directly after a top-level bullet paragraph.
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
    matches!(next.as_bytes(), [b'2'..=b'9', b'.', b' ' | b'\t', ..])
        .then_some(end + line_tail.len() + 2)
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
