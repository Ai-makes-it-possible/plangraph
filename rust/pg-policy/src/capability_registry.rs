//! The capability registry: one fragment per table owner under `capabilities.d/`.
//!
//! [`load`] is the one loader. `capabilities.toml`, the single file the fragments replaced, is
//! refused.

use pg_worker_core::{changelog_docs::git_bytes, run::record::valid_item_key};
use std::{collections::BTreeMap, path::Path};

const DIRECTORY: &str = "capabilities.d";
const REMOVED: &str = "capabilities.toml";
const GONE: &str = "capabilities.toml is gone: put each table of your change into \
                    capabilities.d/<ITEM>.toml and delete the file (docs/ci-gate.md)";
/// The one table without a command of its own, and the only fragment that may hold it.
const SERVERS: &str = "mcp_tools";
const SERVERS_HOME: &str = "capabilities.d/B9A-CAPABILITY-GATE-AND-DECISIVE-DUPLICATES.toml";

/// Merge `(path, text)` fragments in path order, or say why they do not form a registry.
pub fn load(mut sources: Vec<(String, String)>) -> Result<toml::Table, Vec<String>> {
    sources.sort();
    let mut tables = toml::Table::new();
    let mut owners = BTreeMap::<String, String>::new();
    let mut refusals = Vec::new();
    for (path, text) in &sources {
        if !is_fragment(path) {
            refusals.push(format!(
                "{path}: {DIRECTORY}/ holds only <ITEM>.toml files, directly in it"
            ));
            continue;
        }
        let declarations: toml::Table = match toml::from_str(text) {
            Ok(declarations) => declarations,
            Err(error) => {
                refusals.push(format!("{path}: {error}"));
                continue;
            }
        };
        for (name, value) in declarations {
            if name == SERVERS && path != SERVERS_HOME {
                refusals.push(format!("{path}: [{SERVERS}] belongs in {SERVERS_HOME}"));
            }
            if let Some(owner) = owners.get(&name) {
                refusals.push(format!("{owner} and {path} both declare `{name}`"));
            } else {
                owners.insert(name.clone(), path.clone());
                tables.insert(name, value);
            }
        }
    }
    if refusals.is_empty() {
        Ok(tables)
    } else {
        Err(refusals)
    }
}

/// Check the registry committed at `head` and return why it is refused.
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
            DIRECTORY,
            REMOVED,
        ],
    )?;
    let listing = String::from_utf8_lossy(&listing);
    let mut sources = Vec::new();
    let mut refusals = Vec::new();
    for entry in listing.split_terminator('\0') {
        let (mode, object, path) = entry
            .split_once('\t')
            .and_then(|(meta, path)| {
                let mut meta = meta.split(' ');
                Some((meta.next()?, meta.nth(1)?, path))
            })
            .ok_or_else(|| format!("git ls-tree: unexpected entry {entry}"))?;
        // Whatever the removed file is or holds, the one answer is to delete it.
        if path.starts_with(REMOVED) {
            refusals.push(GONE.to_owned());
        } else if !matches!(mode, "100644" | "100755") {
            refusals.push(format!(
                "{path}: not a regular file (git mode {mode}): links and submodules are refused"
            ));
        } else {
            match String::from_utf8(git_bytes(root, &["cat-file", "blob", object])?) {
                Ok(content) => sources.push((path.to_owned(), content)),
                Err(_) => refusals.push(format!("{path}: not valid UTF-8")),
            }
        }
    }
    refusals.dedup();
    refusals.extend(load(sources).err().into_iter().flatten());
    Ok(refusals)
}

/// Whether `name` is a keeper item ID that can name a visible fragment.
fn is_item(name: &str) -> bool {
    !name.starts_with('.') && !name.contains(':') && valid_item_key(&format!("plangraph:{name}"))
}

/// A fragment is `<ITEM>.toml` directly inside the registry directory.
fn is_fragment(path: &str) -> bool {
    path.strip_prefix(DIRECTORY)
        .and_then(|rest| rest.strip_prefix('/'))
        .and_then(|name| name.strip_suffix(".toml"))
        .is_some_and(is_item)
}
