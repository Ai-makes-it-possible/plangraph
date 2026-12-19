//! Committed policy loading and canonical source-keyed fragment validation.
use crate::{changelog_docs::git, workspace_resolver::git_command};
use chrono::NaiveDate;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Read, Seek, Write},
    path::Path,
};

use super::writer_docs_map::{glob_to_regex, parse_named_map};

pub(super) const LEGACY: &str = ".docs-map";
pub(super) const DIRECTORY: &str = "docs-map.d";
pub(super) const POLICY: &str = "docs-map.d/policy";
pub(super) const UNMAPPED: &str = "docs-map.d/unmapped.json";

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Rule {
    pub source: String,
    pub docs: Vec<String>,
}

impl Rule {
    /// Canonical rule equality disregards destination order and repeated alternatives.
    fn new(source: String, mut docs: Vec<String>) -> Self {
        docs.sort();
        docs.dedup();
        Self { source, docs }
    }

    /// Serialize the canonical fragment body, including its final newline.
    fn line(&self) -> String {
        format!("{} -> {}\n", self.source, self.docs.join(", "))
    }
}

#[derive(Default)]
pub(super) struct Snapshot {
    pub present: bool,
    pub fragmented: bool,
    pub date: Option<NaiveDate>,
    pub rules: BTreeSet<Rule>,
    pub unmapped: Option<BTreeSet<String>>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

pub(super) struct TreeEntry<'a> {
    pub mode: &'a str,
    oid: &'a str,
}

/// Return the only permissible fragment path for a trimmed source pattern.
pub fn fragment_path(source: &str) -> String {
    format!(
        "{DIRECTORY}/{:x}.map",
        Sha256::digest(source.trim().as_bytes())
    )
}

/// Parse a NUL-delimited Git tree, retaining entry types for blob validation.
pub(super) fn tree(text: &str) -> Result<BTreeMap<&str, TreeEntry<'_>>, String> {
    text.split_terminator('\0')
        .map(|record| {
            let (header, path) = record.split_once('\t').ok_or("invalid ls-tree record")?;
            let mut fields = header.split(' ');
            let (Some(mode), Some(_), Some(oid), None) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return Err("invalid ls-tree header".into());
            };
            Ok((path, TreeEntry { mode, oid }))
        })
        .collect()
}

/// Read regular policy blobs in one Git process using object IDs from the committed tree.
fn blobs<'a>(
    root: &Path,
    entries: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<BTreeMap<&'a str, Vec<u8>>, String> {
    let ordered: Vec<_> = entries.into_iter().collect();
    let mut requests = tempfile::tempfile().map_err(|error| error.to_string())?;
    for (_, oid) in &ordered {
        writeln!(requests, "{oid}").map_err(|error| error.to_string())?;
    }
    requests.rewind().map_err(|error| error.to_string())?;
    let output = git_command(root)
        .args(["--no-replace-objects", "cat-file", "--batch"])
        .stdin(requests)
        .output()
        .map_err(|error| format!("git cat-file failed: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git cat-file failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let mut stream = BufReader::new(output.stdout.as_slice());
    let mut result = BTreeMap::new();
    for (path, oid) in ordered {
        let read = || format!("{path}:1: unreadable blob {oid}");
        let mut header = String::new();
        stream.read_line(&mut header).map_err(|_| read())?;
        let size = header
            .strip_prefix(&format!("{oid} blob "))
            .and_then(|size| size.trim_end().parse::<u64>().ok())
            .ok_or_else(read)?;
        let mut body = Vec::new();
        stream
            .by_ref()
            .take(size)
            .read_to_end(&mut body)
            .map_err(|_| read())?;
        let mut end = [0];
        stream.read_exact(&mut end).map_err(|_| read())?;
        if body.len() as u64 != size || &end != b"\n" {
            return Err(read());
        }
        result.insert(path, body);
    }
    Ok(result)
}

/// Distinguish content blobs from directories, symbolic links, and submodules.
fn regular(entry: &TreeEntry<'_>) -> bool {
    matches!(entry.mode, "100644" | "100755")
}

/// Load policy for one Git commit or tree. Only the fragment format validates target existence.
pub(super) fn load(root: &Path, rev: &str) -> Result<Snapshot, String> {
    let listing = git(
        root,
        &["ls-tree", "-z", "--full-tree", rev, "--", LEGACY, DIRECTORY],
    )?;
    let top = tree(&listing)?;
    let mut snapshot = Snapshot {
        present: !top.is_empty(),
        fragmented: top.contains_key(DIRECTORY),
        ..Snapshot::default()
    };
    if !snapshot.present {
        return Ok(snapshot);
    }
    if !snapshot.fragmented {
        if !top.get(LEGACY).is_some_and(regular) {
            snapshot
                .errors
                .push(format!("{LEGACY}:1: expected a regular blob"));
            return Ok(snapshot);
        }
        let texts = blobs(root, [(LEGACY, top[LEGACY].oid)])?;
        let text = std::str::from_utf8(&texts[LEGACY])
            .map_err(|error| format!("{LEGACY}:1: invalid UTF-8: {error}"))?;
        let (date, rules, errors) = parse_named_map(text, LEGACY);
        snapshot.date = date;
        snapshot.rules = rules
            .into_iter()
            .map(|(_, source, docs)| Rule::new(source, docs))
            .collect();
        snapshot.errors = errors;
        return Ok(snapshot);
    }
    if top.contains_key(LEGACY) {
        snapshot.errors.push(format!(
            "{LEGACY}:1: both legacy and fragment policies exist"
        ));
    }
    if top[DIRECTORY].mode != "040000" {
        snapshot
            .errors
            .push(format!("{POLICY}:1: fragment policy requires a directory"));
        return Ok(snapshot);
    }
    let listing = git(root, &["ls-tree", "-rz", "--full-tree", rev])?;
    let entries = tree(&listing)?;
    let mut files = Vec::new();
    for (path, entry) in entries.range("docs-map.d/"..) {
        let Some(name) = path.strip_prefix("docs-map.d/") else {
            break;
        };
        if regular(entry)
            && !name.contains('/')
            && (matches!(*path, POLICY | UNMAPPED) || name.ends_with(".map"))
        {
            files.push((*path, entry.oid));
        } else {
            snapshot
                .errors
                .push(format!("{path}:1: unexpected docs-map path or blob type"));
        }
    }
    let mut texts = blobs(root, files)?;
    let unmapped = texts.remove(UNMAPPED);
    match texts
        .get(POLICY)
        .and_then(|body| std::str::from_utf8(body).ok())
    {
        Some(text) => {
            let (date, _, _) = parse_named_map(text, POLICY);
            if date.is_some_and(|date| text == format!("# enforce-after: {date}\n")) {
                snapshot.date = date;
            } else {
                snapshot.errors.push(format!(
                    "{POLICY}:1: expected '# enforce-after: YYYY-MM-DD'"
                ));
            }
        }
        None => snapshot
            .errors
            .push(format!("{POLICY}:1: missing or unreadable policy marker")),
    }
    let mut sources = BTreeMap::new();
    for (path, body) in texts.into_iter().filter(|(path, _)| *path != POLICY) {
        let Ok(text) = std::str::from_utf8(&body) else {
            snapshot.errors.push(format!("{path}:1: invalid UTF-8"));
            continue;
        };
        let (_, rules, mut errors) = parse_named_map(text, path);
        snapshot.errors.append(&mut errors);
        let [(line, source, docs)] = rules.as_slice() else {
            snapshot
                .errors
                .push(format!("{path}:1: expected exactly one mapping rule"));
            continue;
        };
        let rule = Rule::new(source.clone(), docs.clone());
        if text != rule.line() || path != fragment_path(source) {
            snapshot.errors.push(format!(
                "{path}:{line}: noncanonical fragment, expected {}",
                fragment_path(source)
            ));
        }
        if let Some(previous) = sources.insert(source.clone(), path) {
            snapshot.errors.push(format!(
                "{path}:{line}: duplicate source '{source}' also in {previous}"
            ));
        }
        for doc in &rule.docs {
            if !entries.get(doc.as_str()).is_some_and(regular) {
                snapshot
                    .errors
                    .push(format!("{path}:{line}: missing target blob '{doc}'"));
            }
        }
        let matcher = glob_to_regex(source)?;
        if !entries
            .iter()
            .any(|(tracked, entry)| regular(entry) && matcher.is_match(tracked))
        {
            snapshot.warnings.push(format!(
                "{path}:{line}: source '{source}' matches no tracked paths"
            ));
        }
        snapshot.rules.insert(rule);
    }
    if let Some(body) = unmapped {
        snapshot.unmapped = super::writer_docs_coverage::read_inventory(
            &body,
            &snapshot.rules,
            &entries,
            &mut snapshot.errors,
        )?;
    }
    Ok(snapshot)
}

/// Prefix errors and warnings with the checked revision, preserving file and line information.
pub(super) fn at_revision(message: &str, label: &str, rev: &str, fragmented: bool) -> String {
    let location = if fragmented { DIRECTORY } else { LEGACY };
    format!(
        "{message} ({location} at {label} {})",
        &rev[..rev.len().min(8)]
    )
}

/// Return the sorted rules from this checkout, including fixture changes to policy files.
#[cfg(any(test, feature = "test-support"))]
pub fn checkout_rules(root: &Path) -> Result<Vec<(String, Vec<String>)>, String> {
    let dir = root.join(DIRECTORY);
    let paths: Vec<_> = if dir.is_dir() {
        std::fs::read_dir(dir)
            .map_err(|error| error.to_string())?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    } else {
        vec![root.join(LEGACY)]
    };
    let mut rules = Vec::new();
    for path in paths.into_iter().filter(|path| {
        path.ends_with(LEGACY) || path.extension().is_some_and(|extension| extension == "map")
    }) {
        let text = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
        let (_, parsed, errors) = parse_named_map(&text, &path.to_string_lossy());
        if !errors.is_empty() {
            return Err(errors.join("; "));
        }
        rules.extend(parsed.into_iter().map(|(_, source, docs)| (source, docs)));
    }
    rules.sort();
    Ok(rules)
}
