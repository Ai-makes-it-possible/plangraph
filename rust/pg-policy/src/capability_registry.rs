//! The capability registry: `capabilities.toml` plus one fragment per change under
//! `capabilities.d/`, checked as one set of tables.

use pg_worker_core::{changelog_docs::git_bytes, run::record::valid_item_key};
use std::{collections::BTreeMap, path::Path};

const BASE: &str = "capabilities.toml";
const DIRECTORY: &str = "capabilities.d";
const README: &str = "capabilities.d/README.md";

/// Check the registry committed at `head` and return why it is refused, one line per reason.
/// A head without `capabilities.d/` has nothing that could collide and is not judged.
pub fn check(root: &Path, head: &str) -> Result<Vec<String>, String> {
    let listing = git_bytes(
        root,
        &[
            "ls-tree",
            "-r",
            "-z",
            "--full-tree",
            head,
            "--",
            BASE,
            DIRECTORY,
        ],
    )?;
    let listing = String::from_utf8_lossy(&listing);
    let mut entries = Vec::new();
    for entry in listing.split_terminator('\0') {
        let parsed = entry.split_once('\t').and_then(|(meta, path)| {
            let mut meta = meta.split(' ');
            Some((meta.next()?, meta.nth(1)?, path))
        });
        entries.push(parsed.ok_or_else(|| format!("git ls-tree: unexpected entry {entry}"))?);
    }
    if !entries.iter().any(|(_, _, path)| *path != BASE) {
        return Ok(Vec::new());
    }
    // The base file first, so a repeated name is reported as the base file and then the fragment.
    entries.sort_by_key(|(_, _, path)| (*path != BASE, *path));
    let mut owners = BTreeMap::<String, &str>::new();
    let mut refusals = Vec::new();
    for (mode, object, path) in entries {
        if path == README {
            continue;
        }
        if path != BASE && !is_fragment(path) {
            refusals.push(format!(
                "{path}: {DIRECTORY}/ holds only <ITEM>.toml files and its README.md, directly in it"
            ));
            continue;
        }
        if !matches!(mode, "100644" | "100755") {
            refusals.push(format!(
                "{path}: not a regular file (git mode {mode}): links and submodules are refused"
            ));
            continue;
        }
        let Ok(text) = String::from_utf8(git_bytes(root, &["cat-file", "blob", object])?) else {
            refusals.push(format!("{path}: not valid UTF-8"));
            continue;
        };
        let tables: toml::Table = match toml::from_str(&text) {
            Ok(tables) => tables,
            Err(error) => {
                refusals.push(format!("{path}: {}", one_line(&error.to_string())));
                continue;
            }
        };
        for (name, value) in tables {
            let documented = value
                .get("documentation")
                .and_then(toml::Value::as_str)
                .is_some_and(|page| !page.trim().is_empty());
            if !documented {
                refusals.push(format!(
                    "{path}: `{name}` is not a table with a `documentation` string"
                ));
            }
            match owners.get(&name) {
                Some(owner) => {
                    refusals.push(format!("{owner} and {path} both declare `{name}`"));
                }
                None => {
                    owners.insert(name, path);
                }
            }
        }
    }
    Ok(refusals)
}

/// A TOML diagnostic spans several lines; the gate reports one line per refusal.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A fragment is `<ITEM>.toml` directly inside the registry directory.
fn is_fragment(path: &str) -> bool {
    path.strip_prefix(DIRECTORY)
        .and_then(|rest| rest.strip_prefix('/'))
        .and_then(|name| name.strip_suffix(".toml"))
        .is_some_and(|item| {
            !item.starts_with('.')
                && !item.contains(':')
                && valid_item_key(&format!("plangraph:{item}"))
        })
}
