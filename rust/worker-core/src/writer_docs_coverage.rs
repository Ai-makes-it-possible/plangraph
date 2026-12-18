//! Keep a committed inventory of historical source paths without documentation coverage.
use super::writer_docs_map_snapshot::{load, Rule, Snapshot, TreeEntry, UNMAPPED};
use crate::writer_docs_map::glob_to_regex;
use regex::RegexSet;
use std::{collections::BTreeSet, path::Path};

/// Classify tracked source in the repository's Rust, application, tools, and deployment trees.
fn source(path: &str, mode: &str) -> bool {
    let Some((area, name)) = path.split_once('/') else {
        return false;
    };
    if !matches!(area, "rust" | "src" | "tools" | "deploy") {
        return false;
    }
    let name = name.strip_suffix(".in").unwrap_or(name);
    let filename = name.rsplit('/').next().unwrap_or_default();
    let extension = filename.rsplit_once('.').map(|(_, extension)| extension);
    matches!(
        extension,
        Some(
            "rs" | "py"
                | "pyi"
                | "sh"
                | "bash"
                | "fish"
                | "ps1"
                | "psm1"
                | "cmd"
                | "css"
                | "html"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "ts"
                | "tsx"
                | "sql"
                | "service"
                | "timer"
                | "path"
                | "target"
                | "socket"
        )
    ) || (extension.is_none() && mode == "100755")
}

/// Find tracked source paths which have no matching documentation rule.
pub(super) fn uncovered(
    rules: &BTreeSet<Rule>,
    entries: &std::collections::BTreeMap<&str, TreeEntry<'_>>,
) -> Result<BTreeSet<String>, String> {
    let patterns = rules
        .iter()
        .map(|rule| glob_to_regex(&rule.source))
        .collect::<Result<Vec<_>, _>>()?;
    let matcher = RegexSet::new(patterns.iter().map(regex::Regex::as_str))
        .map_err(|error| format!("docs-map coverage: {error}"))?;
    Ok(entries
        .iter()
        .filter(|(path, entry)| source(path, entry.mode) && !matcher.is_match(path))
        .map(|(path, _)| (*path).to_owned())
        .collect())
}

/// Return the canonical JSON inventory for the specified committed snapshot.
pub fn render_unmapped(root: &Path, revision: &str) -> Result<String, String> {
    let revision = crate::changelog_docs::resolve(root, revision)?;
    let snapshot = load(root, &revision)?;
    let listing = crate::changelog_docs::git(root, &["ls-tree", "-rz", "--full-tree", &revision])?;
    let entries = super::writer_docs_map_snapshot::tree(&listing)?;
    let paths = uncovered(&snapshot.rules, &entries)?;
    serde_json::to_string_pretty(&paths)
        .map(|text| text + "\n")
        .map_err(|error| error.to_string())
}

/// Compare the recorded inventory to the immutable head and retain only shrinking changes.
pub(super) fn audit(
    root: &Path,
    base_rev: &str,
    base: &Snapshot,
    head: &Snapshot,
    errors: &mut Vec<String>,
) -> Result<(), String> {
    match (&base.unmapped, &head.unmapped) {
        (None, None) => (),
        (Some(_), None) => errors.push(format!("{UNMAPPED}:1: coverage ratchet was removed")),
        (prior, Some(current)) => {
            let initial;
            let allowed = if let Some(prior) = prior {
                prior
            } else {
                let listing =
                    crate::changelog_docs::git(root, &["ls-tree", "-rz", "--full-tree", base_rev])?;
                initial = uncovered(
                    &base.rules,
                    &super::writer_docs_map_snapshot::tree(&listing)?,
                )?;
                &initial
            };
            for path in current.difference(allowed) {
                errors.push(format!("{UNMAPPED}:1: coverage ratchet grew: {path}"));
            }
        }
    }
    Ok(())
}

/// Refuse an inventory with duplicate, unsorted, obsolete, or missing paths.
pub(super) fn read_inventory(
    body: &[u8],
    rules: &BTreeSet<Rule>,
    entries: &std::collections::BTreeMap<&str, TreeEntry<'_>>,
    errors: &mut Vec<String>,
) -> Result<Option<BTreeSet<String>>, String> {
    let paths: Vec<String> = match serde_json::from_slice(body) {
        Ok(paths) => paths,
        Err(error) => {
            errors.push(format!(
                "{UNMAPPED}:1: malformed coverage inventory: {error}"
            ));
            return Ok(None);
        }
    };
    if paths.windows(2).any(|pair| pair[0] >= pair[1]) {
        errors.push(format!("{UNMAPPED}:1: paths must be unique and sorted"));
    }
    let recorded: BTreeSet<_> = paths.into_iter().collect();
    let actual = uncovered(rules, entries)?;
    for path in actual.difference(&recorded) {
        errors.push(format!("{UNMAPPED}:1: unmapped source: {path}"));
    }
    for path in recorded.difference(&actual) {
        errors.push(format!(
            "{UNMAPPED}:1: remove '{path}' from the coverage inventory"
        ));
    }
    Ok(Some(recorded))
}
