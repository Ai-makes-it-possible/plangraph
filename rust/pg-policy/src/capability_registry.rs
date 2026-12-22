//! The capability registry: which documentation describes each command or behaviour.
//!
//! Each table owner keeps its tables in `capabilities.d/<ITEM>.toml`, so parallel changes add
//! separate files. A branch that started before the fragments may bring `capabilities.toml` back:
//! its tables count when no fragment declares them, and the gate says where to move them.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::Command,
};

const DIRECTORY: &str = "capabilities.d";
const LEGACY: &str = "capabilities.toml";

/// The merged declarations.
#[derive(Debug, Default)]
pub struct Registry {
    /// Every declaration, by its table name.
    pub tables: toml::Table,
    /// Names that only the old single file declares.
    pub legacy: Vec<String>,
}

/// What the gate prints about one committed registry.
#[derive(Debug, Default)]
pub struct Findings {
    /// Reasons to fail the gate.
    pub refusals: Vec<String>,
    /// Advice that leaves the gate green.
    pub notes: Vec<String>,
}

/// Merge `(repository path, TOML text)` sources: the fragments in path order, then the old file.
/// Every unreadable or misplaced source and every top-level name declared a second time is a
/// refusal that names the files.
pub fn load(mut sources: Vec<(String, String)>) -> Result<Registry, Vec<String>> {
    sources.sort_by_cached_key(|(path, _)| (path == LEGACY, path.clone()));
    let mut registry = Registry::default();
    let mut owners = BTreeMap::<String, String>::new();
    let mut refusals = Vec::new();
    for (path, text) in sources {
        if path != LEGACY && !is_fragment(&path) {
            refusals.push(format!(
                "{path}: {DIRECTORY}/ holds only <ITEM>.toml files, directly in it"
            ));
            continue;
        }
        let tables = match toml::from_str::<toml::Table>(&text) {
            Ok(tables) => tables,
            Err(error) => {
                refusals.push(format!("{path}: {error}"));
                continue;
            }
        };
        for (name, declaration) in tables {
            if let Some(owner) = owners.get(&name) {
                let advice = if path == LEGACY {
                    format!(": delete it from {LEGACY} and carry any edit into {owner}")
                } else {
                    String::new()
                };
                refusals.push(format!("{owner} and {path} both declare `{name}`{advice}"));
                continue;
            }
            if path == LEGACY {
                registry.legacy.push(name.clone());
            }
            owners.insert(name.clone(), path.clone());
            registry.tables.insert(name, declaration);
        }
    }
    if refusals.is_empty() {
        Ok(registry)
    } else {
        Err(refusals)
    }
}

/// Load the registry committed at `head` and say where the old file's tables belong.
pub fn check(root: &Path, base: &str, head: &str) -> Result<Findings, String> {
    let listing = git(
        root,
        &[
            "ls-tree",
            "-r",
            "-z",
            "--full-tree",
            "--name-only",
            head,
            "--",
            DIRECTORY,
            LEGACY,
        ],
    )?;
    let sources = listing
        .split_terminator('\0')
        .map(|path| {
            let text = git(root, &["cat-file", "blob", &format!("{head}:{path}")])
                .map_err(|error| format!("{path}: {error}"))?;
            Ok((path.to_owned(), text))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let returned = sources.iter().any(|(path, _)| path == LEGACY);
    let (refusals, tables) = match load(sources) {
        Ok(registry) => {
            let names: Vec<_> = registry.legacy.iter().map(|n| format!("`{n}`")).collect();
            (Vec::new(), names.join(", "))
        }
        Err(refusals) => (refusals, "its new tables".to_owned()),
    };
    let mut notes = Vec::new();
    if returned && tables.is_empty() {
        notes.push(format!("{LEGACY} declares nothing: delete it"));
    } else if returned {
        let item = item(root, base, head)?;
        let hint = match item.as_str() {
            "<ITEM>" => " (<ITEM> is the keeper item that declares them)",
            _ => "",
        };
        notes.push(format!(
            "{LEGACY} is the old single file: move {tables} to {DIRECTORY}/{item}.toml and delete \
             {LEGACY}{hint}"
        ));
    }
    Ok(Findings { refusals, notes })
}

/// A regular fragment is a `.toml` file directly inside the registry directory.
fn is_fragment(path: &str) -> bool {
    path.strip_prefix(DIRECTORY)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|name| !name.contains('/') && name.ends_with(".toml"))
}

/// The one keeper item named by the commits in `base..head` that touched the old file.
fn item(root: &Path, base: &str, head: &str) -> Result<String, String> {
    let trailers = git(
        root,
        &[
            "log",
            "--no-notes",
            "--format=%(trailers:key=Plan-Item,valueonly)",
            &format!("{base}..{head}"),
            "--",
            LEGACY,
        ],
    )?;
    let keys: BTreeSet<_> = trailers
        .split_whitespace()
        .filter_map(|key| key.rsplit(':').next())
        .collect();
    Ok(match keys.first() {
        Some(key) if keys.len() == 1 => (*key).to_owned(),
        _ => "<ITEM>".to_owned(),
    })
}

/// Read git output from the checkout under `root`.
fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    String::from_utf8(output.stdout).map_err(|error| error.to_string())
}
