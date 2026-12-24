//! Validate the canonical triplet independently of how its bytes were acquired.

use super::{
    full_sha,
    prerequisites::{self, Prerequisites},
    relative_path, rows,
};
use crate::{batch_size::spec_facts, runner::download::sha256_bytes};
use saphyr::{LoadableYamlNode, Yaml};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(super) struct Verified<'a> {
    pub(super) key: String,
    pub(super) base: &'a str,
    pub(super) digests: Value,
    pub(super) prerequisites: Option<Prerequisites>,
    pub(super) design: String,
}

/// Validate identity, hashes, row links, and dispatch declarations over the supplied bytes.
pub(super) fn validate<'a>(
    id: &str,
    project: Option<&str>,
    spec: &'a str,
    tree: &str,
    card: &str,
    strict: bool,
) -> Result<Verified<'a>, String> {
    let digests = json!({
        "spec": sha256_bytes(spec.as_bytes()),
        "card": sha256_bytes(card.as_bytes()),
        "tree": sha256_bytes(tree.as_bytes())
    });
    let heading = format!("# {id}");
    if spec.lines().next() != Some(heading.as_str()) {
        return Err(format!("{id}: Markdown heading must name the item"));
    }
    let source = header(spec, "plan_source")?;
    if !source
        .split(|c: char| !c.is_ascii_hexdigit())
        .any(|part| part.len() == 64)
    {
        return Err("plan_source: missing SHA-256".into());
    }
    let base = header(spec, "base commit")?;
    if !full_sha(base) {
        return Err("base commit: expected full Git object ID".into());
    }
    header(spec, "evidence_after_deploy")?;
    for (field, value) in [
        ("card SHA-256", &digests["card"]),
        ("tree SHA-256", &digests["tree"]),
    ] {
        if header(spec, field)? != value.as_str().unwrap() {
            return Err(format!("{field}: digest mismatch"));
        }
    }
    let ids = rows::validate(spec)?;
    let yaml = load_card(card)?;
    let card_doc = &yaml[0];
    validate_scope(id, project, tree, card_doc, &ids)?;
    let owner = card_doc
        .as_mapping_get("project")
        .and_then(Yaml::as_str)
        .unwrap();
    let key = format!("{owner}:{id}");
    super::key_parts(&key)?;
    let prerequisites = prerequisites::validate(&key, spec, card_doc)?;
    if prerequisites.is_some()
        && !card_doc
            .as_mapping_get("cards")
            .and_then(Yaml::as_mapping)
            .is_some_and(|cards| cards.len() == 1)
    {
        return Err("prerequisites: card must name exactly one item".into());
    }
    if strict && prerequisites.is_none() {
        return Err("prerequisites: legacy packet requires classification".into());
    }
    let typed_facts = spec_facts::check_prose(spec)?;
    let design = if typed_facts {
        spec_facts::render_validated_card(spec.to_owned(), card_doc)?
    } else {
        spec.to_owned()
    };
    Ok(Verified {
        key,
        base,
        digests,
        prerequisites,
        design,
    })
}

/// Parse a card as the spec tools do: exactly one YAML document.
pub(super) fn load_card(card: &str) -> Result<Vec<Yaml<'_>>, String> {
    let yaml = Yaml::load_from_str(card).map_err(|e| format!("card: {e}"))?;
    if yaml.len() != 1 {
        return Err("card: expected one YAML document".into());
    }
    Ok(yaml)
}

/// Require a single nonempty header value for a canonical field.
fn header<'a>(spec: &'a str, label: &str) -> Result<&'a str, String> {
    let prefix = format!("- {label}. ");
    let mut values = spec
        .lines()
        .filter_map(|line| line.strip_prefix(&prefix))
        .map(str::trim);
    let value = values
        .next()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{label}: missing header"))?;
    if values.next().is_some() {
        return Err(format!("{label}: duplicate header"));
    }
    Ok(value)
}

/// Ensure both scope sources agree and all tree row references are valid.
fn validate_scope(
    id: &str,
    project: Option<&str>,
    tree: &str,
    card: &Yaml<'_>,
    ids: &BTreeSet<&str>,
) -> Result<(), String> {
    let owner = card
        .as_mapping_get("project")
        .and_then(Yaml::as_str)
        .filter(|owner| !owner.is_empty())
        .ok_or("card project: missing")?;
    if let Some(project) = project.filter(|project| *project != owner) {
        return Err(format!("card project: expected {project}, found {owner}"));
    }
    let facts = card
        .as_mapping_get("cards")
        .and_then(|cards| cards.as_mapping_get(id))
        .ok_or_else(|| format!("card: missing {id}"))?;
    for field in ["outcome", "check_cmd"] {
        if !facts
            .as_mapping_get(field)
            .and_then(Yaml::as_str)
            .is_some_and(|value| !value.trim().is_empty())
        {
            return Err(format!("card {id}.{field}: missing text"));
        }
    }
    let mut lines = tree.lines();
    if lines.next() != Some("path\tdisposition\trequired\trow IDs\tlabel") {
        return Err("tree row 1: invalid header".into());
    }
    let mut paths = BTreeSet::new();
    for (index, line) in lines.enumerate() {
        let columns: Vec<_> = line.split('\t').collect();
        let row = index + 2;
        let [path, disposition, required, links, label] = columns.as_slice() else {
            return Err(format!("tree row {row}: expected five columns"));
        };
        if !relative_path(path.strip_suffix('/').unwrap_or(path))
            || !matches!(*disposition, "read" | "write" | "caller" | "sibling")
            || !matches!(*required, "yes" | "no")
            || label.trim().is_empty()
            || links.trim().is_empty()
        {
            return Err(format!(
                "tree row {row} ({path}): invalid value or missing row IDs"
            ));
        }
        if !paths.insert((*disposition, *path)) {
            return Err(format!(
                "tree row {row} ({path}): duplicate {disposition} path"
            ));
        }
        for entry in links.split_whitespace() {
            if !ids.contains(entry) {
                return Err(format!("tree row {row} ({path}): dangling link {entry}"));
            }
        }
    }
    for (field, disposition) in [("write_set", "write"), ("read_set", "read")] {
        let scope = facts
            .as_mapping_get(field)
            .and_then(Yaml::as_sequence)
            .ok_or_else(|| format!("card {id}.{field}: expected sequence"))?;
        let mut declared = BTreeSet::new();
        for entry in scope {
            let path = entry
                .as_str()
                .filter(|path| relative_path(path.strip_suffix('/').unwrap_or(path)))
                .ok_or_else(|| format!("card {id}.{field}: invalid path"))?;
            if !declared.insert(path) {
                return Err(format!("card {id}.{field}: duplicate path {path}"));
            }
            let covered = paths
                .iter()
                .any(|(kind, tree)| *kind == disposition && covers(path, tree));
            if !covered {
                return Err(format!("card {id}.{field} ({path}): no matching tree row"));
            }
        }
        if disposition == "write" && declared.is_empty() {
            return Err(format!("card {id}.{field}: missing files"));
        }
        for (_, path) in paths.iter().filter(|(kind, _)| *kind == disposition) {
            if !declared.iter().any(|scope| covers(scope, path)) {
                return Err(format!(
                    "tree {disposition} row {path}: outside card {id}.{field}"
                ));
            }
        }
    }
    Ok(())
}

/// Treat a card folder as covering its descendants and a file as an exact path.
fn covers(scope: &str, path: &str) -> bool {
    scope == path || (scope.ends_with('/') && path.starts_with(scope))
}
