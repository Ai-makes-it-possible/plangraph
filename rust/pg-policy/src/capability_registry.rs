//! The capability registry: one fragment per table owner under `capabilities.d/`.
//!
//! [`load`] is the one loader. `capabilities.toml`, the old single file, is accepted for tables
//! that no fragment declares, so a branch that still carries it keeps working.

use pg_worker_core::{changelog_docs::git_bytes, run::record::valid_item_key};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

const DIRECTORY: &str = "capabilities.d";
const LEGACY: &str = "capabilities.toml";
/// The one table without a command of its own, and the only fragment that may hold it.
const SERVERS: &str = "mcp_tools";
const SERVERS_HOME: &str = "capabilities.d/B9A-CAPABILITY-GATE-AND-DECISIVE-DUPLICATES.toml";

/// The merged registry.
#[derive(Debug)]
pub struct Registry {
    pub tables: toml::Table,
    /// Names that only `capabilities.toml` declares.
    pub legacy: Vec<String>,
}

/// Why sources do not form a registry.
#[derive(Debug)]
pub struct Refused {
    pub refusals: Vec<String>,
    /// Names that only `capabilities.toml` declares, as far as the sources could be read.
    pub legacy: Vec<String>,
}

/// What the gate prints for the committed registry.
pub struct Findings {
    pub refusals: Vec<String>,
    pub notes: Vec<String>,
}

/// Merge `(path, text)` sources: fragments in path order, then `capabilities.toml`.
pub fn load(mut sources: Vec<(String, String)>) -> Result<Registry, Refused> {
    sources.sort_by_cached_key(|(path, _)| (path == LEGACY, path.clone()));
    let mut tables = toml::Table::new();
    let mut legacy = Vec::new();
    let mut owners = BTreeMap::<String, String>::new();
    let mut refusals = Vec::new();
    for (path, text) in &sources {
        let old = path == LEGACY;
        if !old && !is_fragment(path) {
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
            if name == SERVERS && !old && path != SERVERS_HOME {
                refusals.push(format!("{path}: [{SERVERS}] belongs in {SERVERS_HOME}"));
            } else if let Some(owner) = owners.get(&name) {
                let advice = match (old, tables.get(&name) == Some(&value)) {
                    (false, _) => String::new(),
                    (true, true) => " (same content)".to_owned(),
                    (true, false) => format!(" and differ: carry the newer text into {owner}"),
                };
                refusals.push(format!("{owner} and {path} both declare `{name}`{advice}"));
            } else {
                if old {
                    legacy.push(name.clone());
                }
                owners.insert(name.clone(), path.clone());
                tables.insert(name, value);
            }
        }
    }
    if refusals.is_empty() {
        Ok(Registry { tables, legacy })
    } else {
        Err(Refused { refusals, legacy })
    }
}

/// Load the registry committed at `head` and say where the old file's tables belong.
pub fn check(root: &Path, head: &str) -> Result<Findings, String> {
    // Pathspecs are relative to Git's directory, so every command runs at the top of the tree.
    let top = text(root, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(top.trim_end_matches('\n'));
    let listing = text(
        &root,
        &[
            "ls-tree",
            "-r",
            "-z",
            "--full-tree",
            head,
            "--",
            DIRECTORY,
            LEGACY,
        ],
    )?;
    let mut sources = Vec::new();
    let mut unreadable = Vec::new();
    for entry in listing.split_terminator('\0') {
        let (mode, object, path) = entry
            .split_once('\t')
            .and_then(|(meta, path)| {
                let mut meta = meta.split(' ');
                Some((meta.next()?, meta.nth(1)?, path))
            })
            .ok_or_else(|| format!("git ls-tree: unexpected entry {entry}"))?;
        if !matches!(mode, "100644" | "100755") {
            unreadable.push(format!(
                "{path}: not a regular file (git mode {mode}): links and submodules are refused"
            ));
            continue;
        }
        match String::from_utf8(git_bytes(&root, &["cat-file", "blob", object])?) {
            Ok(content) => sources.push((path.to_owned(), content)),
            Err(_) => unreadable.push(format!("{path}: not valid UTF-8")),
        }
    }
    // Advice about the old file needs its content: an unreadable one is only refused.
    let old = sources
        .iter()
        .find(|(path, _)| path == LEGACY)
        .filter(|(_, content)| toml::from_str::<toml::Table>(content).is_ok())
        .map(|(_, content)| content.clone());
    let (legacy, refused) = match load(sources) {
        Ok(registry) => (registry.legacy, Vec::new()),
        Err(refused) => (refused.legacy, refused.refusals),
    };
    let notes = match old {
        None => Vec::new(),
        Some(_) if legacy.is_empty() => vec![format!(
            "{LEGACY} declares no table of its own: delete it (git rm {LEGACY})"
        )],
        Some(_) => moves(&root, head, &legacy)?,
    };
    unreadable.extend(refused);
    Ok(Findings {
        refusals: unreadable,
        notes,
    })
}

/// Say which fragment takes each table that only the old file declares, one line per fragment.
fn moves(root: &Path, head: &str, names: &[String]) -> Result<Vec<String>, String> {
    let blame = text(root, &["blame", "--porcelain", head, "--", LEGACY])?;
    let writers = header_commits(&blame);
    let mut targets = BTreeMap::<String, Vec<String>>::new();
    for name in names {
        let target = match writers.get(name) {
            _ if name == SERVERS => SERVERS_HOME.to_owned(),
            Some(commit) => fragment_of(root, commit)?,
            None => format!("{DIRECTORY}/<ITEM>.toml, <ITEM> being its keeper item"),
        };
        targets.entry(target).or_default().push(format!("`{name}`"));
    }
    let mut notes: Vec<_> = targets
        .into_iter()
        .map(|(target, names)| {
            let names = names.join(", ");
            format!("{LEGACY} is the old single file: move {names} to {target}")
        })
        .collect();
    notes.push(format!(
        "after every move, delete {LEGACY} (git rm {LEGACY})"
    ));
    Ok(notes)
}

/// The commit that last wrote each table header line, from `git blame --porcelain`.
fn header_commits(blame: &str) -> BTreeMap<String, &str> {
    let mut commits = BTreeMap::new();
    let mut commit = "";
    for line in blame.lines() {
        if let Some(content) = line.strip_prefix('\t') {
            if content.starts_with('[') {
                if let Ok(header) = toml::from_str::<toml::Table>(content) {
                    commits.extend(header.keys().map(|name| (name.clone(), commit)));
                }
            }
        } else if let Some(object) = line
            .split(' ')
            .next()
            .filter(|word| word.len() >= 40 && word.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            commit = object;
        }
    }
    commits
}

/// The fragment named by the one keeper item in the trailers of `commit`.
fn fragment_of(root: &Path, commit: &str) -> Result<String, String> {
    let format = "--format=%(trailers:key=Plan-Item,key=Plan-Item-Part,valueonly)";
    let trailers = text(root, &["log", "-1", "--no-notes", format, commit])?;
    let items: BTreeSet<_> = trailers
        .split_whitespace()
        .filter_map(|word| word.strip_prefix("plangraph:"))
        .filter(|item| is_item(item))
        .collect();
    if let (Some(item), 1) = (items.first(), items.len()) {
        return Ok(format!("{DIRECTORY}/{item}.toml"));
    }
    let named = Vec::from_iter(items).join(", ");
    let named = match named.as_str() {
        "" => named,
        _ => format!(" (it names {named})"),
    };
    let short = commit.get(..8).unwrap_or(commit);
    Ok(format!(
        "{DIRECTORY}/<ITEM>.toml, <ITEM> being the keeper item of commit {short}{named}"
    ))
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

/// A Git command's output as text, from the cleaned environment of the changelog check.
fn text(root: &Path, args: &[&str]) -> Result<String, String> {
    git_bytes(root, args).map(|out| String::from_utf8_lossy(&out).into_owned())
}
