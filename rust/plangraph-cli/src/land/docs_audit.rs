//! Audit the exact landed range and deliver a follow-up per missing mapped update.
use super::docs_fold_git::read;
use crate::ci_watch::keeper::{self, SliceKeeper};
use pg_worker_core::changelog_docs::{self, MissingDocs};
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::Path,
};

/// Apply the CI policy to the landed range, list stale citations, and file missing-doc gaps.
pub(super) fn run(root: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    if base == head {
        return Ok(Vec::new());
    }
    let report = changelog_docs::check(root, base, head, None)?;
    let mut lines = vec![format!(
        "docs check {base}..{head}: {} gap(s), {} policy error(s), {} warning(s), {}",
        report.missing_docs.len(),
        report.docs_errors.len() + report.problems.len(),
        report.docs_warnings.len(),
        report.unmapped_sources.map_or_else(
            || "coverage ratchet unavailable on this revision".into(),
            |count| format!("{count} existing unmapped source path(s)"),
        )
    )];
    lines.extend(
        report
            .problems
            .iter()
            .chain(&report.docs_errors)
            .map(|line| format!("docs check: {line}")),
    );
    lines.extend(
        report
            .docs_warnings
            .iter()
            .map(|line| format!("docs check warning: {line}")),
    );
    lines.extend(stale_citations(root, base, head)?);
    if !report.missing_docs.is_empty() {
        let settings = ["PG_URL", "PG_TOKEN_FILE"]
            .into_iter()
            .filter_map(|key| std::env::var(key).ok().map(|value| (key.to_owned(), value)))
            .collect();
        let definitions = definitions(root, base, head, &report.missing_docs)?;
        match keeper::http(&settings).and_then(|mut keeper| file_gaps(&mut keeper, definitions)) {
            Ok(keys) => lines.extend(keys.into_iter().map(|key| format!("docs gap filed: {key}"))),
            Err(error) => {
                // Settlement surfaces the diagnostic even though documentation follow-up delivery is advisory.
                lines.push(format!(
                    "docs gap delivery failed for {base}..{head}: {error}"
                ));
            }
        }
    }
    Ok(lines)
}

/// Resolve the commits responsible for each changed path and build stable Keeper definitions.
fn definitions(
    root: &Path,
    base: &str,
    head: &str,
    gaps: &[MissingDocs],
) -> Result<BTreeMap<String, Value>, String> {
    let range = format!("{base}..{head}");
    let mut definitions = BTreeMap::new();
    for gap in gaps {
        let commits = read(
            root,
            &[
                "--literal-pathspecs",
                "log",
                "--full-history",
                "--format=%H",
                &range,
                "--",
                &gap.path,
            ],
        )?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(", ");
        let digest = Sha256::digest(format!(
            "{range}\0{}\0{}\0{}",
            gap.path,
            gap.source,
            gap.docs.join("\0")
        ));
        let hex = format!("{digest:x}");
        let id = format!("LAND-DOCS-{}", &hex[..24]);
        let description = format!(
            "Why: Documentation for {} was missing in landed range {range}. Touching commits: {commits}.\nHow: Update one of the docs mapped by '{}': {}.",
            gap.path, gap.source, gap.docs.join(", "),
        );
        definitions.insert(
            format!("plangraph:{id}"),
            json!({
                "project": "plangraph", "id": id, "kind": "task", "priority": 8,
                "title": format!("Update documentation for {}",
                    gap.path.chars().take(160).collect::<String>()),
                "description": description,
                "done_criteria": "At least one of the mapped docs explains the landed change.",
            }),
        );
    }
    Ok(definitions)
}

/// Treat a previously created key as delivered so settlement retries do not duplicate tasks.
fn file_gaps(
    keeper: &mut impl SliceKeeper,
    definitions: BTreeMap<String, Value>,
) -> Result<Vec<String>, String> {
    let mut delivered = Vec::new();
    for (key, definition) in definitions {
        if keeper.show(&key)?.is_none() {
            if let Err(error) = keeper.create_items(vec![definition]) {
                if keeper.show(&key)?.is_none() {
                    return Err(format!("{key}: {error}"));
                }
            }
        }
        delivered.push(key);
    }
    Ok(delivered)
}

/// Identify raw declarations removed from files that still exist in the landed tree.
fn removed_symbols(root: &Path, base: &str, head: &str) -> Result<BTreeSet<String>, String> {
    let changes = read(
        root,
        &[
            "diff",
            "--no-ext-diff",
            "--no-color",
            "--no-renames",
            "--unified=0",
            base,
            head,
            "--",
            "*.rs",
            "*.py",
        ],
    )?;
    let declaration = Regex::new(r"^\s*(?:(?:pub(?:\([^)]*\))?|async|unsafe|const|extern)\s+)*(?:fn|struct|enum|trait|type|const|static|def|class)\s+([A-Za-z_][A-Za-z0-9_]*)").unwrap();
    let mut deleted = BTreeSet::new();
    let mut added = BTreeSet::new();
    let mut path = "";
    for line in changes.lines() {
        if line.starts_with("diff --git ") {
            path = "";
        } else if let Some(file) = line.strip_prefix("+++ b/") {
            path = file;
        } else if line.starts_with("@@") || path.is_empty() {
            continue;
        } else if let Some(sign @ (b'+' | b'-')) = line.as_bytes().first() {
            if let Some(capture) = declaration.captures(&line[1..]) {
                let key = format!("{path}::{}", &capture[1]);
                if *sign == b'-' {
                    deleted.insert(key);
                } else {
                    added.insert(key);
                }
            }
        }
    }
    // A declaration can move within a file or exist in another impl. Read head to distinguish those cases.
    let mut symbols = BTreeSet::new();
    let mut files = BTreeMap::new();
    for key in deleted.difference(&added) {
        let (path, _) = key.rsplit_once("::").expect("qualified symbol");
        if !files.contains_key(path) {
            let text = read(root, &["show", &format!("{head}:{path}")])?;
            let names = text
                .lines()
                .filter_map(|line| {
                    declaration
                        .captures(line)
                        .map(|capture| capture[1].to_owned())
                })
                .collect::<BTreeSet<_>>();
            files.insert(path, names);
        }
        if let Some((_, symbol)) = key.rsplit_once("::") {
            if !files[path].contains(symbol) {
                symbols.insert(key.clone());
            }
        }
    }
    Ok(symbols)
}

/// Scan committed Markdown for references to paths or qualified declarations removed in this range.
fn stale_citations(root: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    let deleted = read(
        root,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--diff-filter=D",
            base,
            head,
            "--",
        ],
    )?;
    let mut removed = removed_symbols(root, base, head)?;
    removed.extend(
        deleted
            .split_terminator('\0')
            .filter(|path| !path.contains(['\n', '\r']))
            .map(str::to_owned),
    );
    if removed.is_empty() {
        return Ok(Vec::new());
    }
    let mut patterns = tempfile::NamedTempFile::new().map_err(|error| error.to_string())?;
    for pattern in &removed {
        writeln!(patterns, "{pattern}").map_err(|error| error.to_string())?;
    }
    let output = pg_worker_core::workspace_resolver::git_command(root)
        .args(["--no-replace-objects", "grep", "-I", "-n", "-z", "-F", "-f"])
        .arg(patterns.path())
        .args([head, "--", "*.md"])
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.code() == Some(1) {
        return Ok(Vec::new());
    }
    if !output.status.success() {
        return Err(format!(
            "docs citation scan: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let mut stale = Vec::new();
    for record in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = record.splitn(3, '\0');
        let (Some(document), Some(line), Some(text)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let document = document
            .strip_prefix(head)
            .and_then(|path| path.strip_prefix(':'))
            .unwrap_or(document);
        for citation in &removed {
            if text.match_indices(citation).any(|(offset, matched)| {
                let embedded = |c: char| c.is_alphanumeric() || "/_-.%".contains(c);
                !text[..offset].ends_with(embedded)
                    && !text[offset + matched.len()..].starts_with(embedded)
            }) {
                stale.push(format!("{document}:{line}: stale reference to {citation}"));
            }
        }
    }
    Ok(stale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::land::build_tests::g;

    #[derive(Default)]
    struct KeeperFixture(BTreeMap<String, Value>);

    impl SliceKeeper for KeeperFixture {
        fn show(&mut self, key: &str) -> Result<Option<Value>, String> {
            Ok(self.0.get(key).cloned())
        }

        fn create_items(&mut self, items: Vec<Value>) -> Result<(), String> {
            for item in items {
                let key = format!("plangraph:{}", item["id"].as_str().unwrap());
                assert!(self.0.insert(key, item).is_none());
            }
            Ok(())
        }

        fn edit_definition(&mut self, _: &str, _: Value) -> Result<(), String> {
            panic!("docs audit must not edit a filed definition")
        }
    }

    /// A landed range files one item for each missing doc and finds newly stale citations.
    #[test]
    fn docs_audit_names_commits_and_files_each_gap_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        g(root, &["init", "-qb", "main"]);
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            ".docs-map",
            "rust/a.rs -> docs/A.md\nrust/b.rs -> docs/B.md\n",
        );
        write("rust/a.rs", "pub fn removed() {}\n");
        write("rust/b.rs", "pub fn kept() {}\n");
        write("rust/deleted.rs", "pub fn gone() {}\n");
        write(
            "docs/A.md",
            "See `rust/a.rs::removed` and `rust/deleted.rs`.\n",
        );
        write("docs/B.md", "Reference\n");
        g(root, &["add", "-A"]);
        g(root, &["commit", "-qm", "base"]);
        let base = g(root, &["rev-parse", "HEAD"]);
        write("rust/a.rs", "pub fn replacement() {}\n");
        write("rust/b.rs", "pub fn kept() { let _x = 1; }\n");
        g(root, &["rm", "rust/deleted.rs"]);
        g(
            root,
            &["commit", "-qam", "feature\n\nChangelog: skip (fixture)"],
        );
        let head = g(root, &["rev-parse", "HEAD"]);

        let report = changelog_docs::check(root, &base, &head, None).unwrap();
        let definitions = definitions(root, &base, &head, &report.missing_docs).unwrap();
        assert_eq!(definitions.len(), 2);
        assert!(definitions
            .values()
            .all(|definition| definition["description"].as_str().unwrap().contains(&head)));
        let mut keeper = KeeperFixture::default();
        let delivered = file_gaps(&mut keeper, definitions.clone()).unwrap();
        assert_eq!(file_gaps(&mut keeper, definitions).unwrap(), delivered);
        assert_eq!(keeper.0.len(), 2);
        let stale = stale_citations(root, &base, &head).unwrap();
        assert_eq!(
            stale,
            [
                "docs/A.md:1: stale reference to rust/a.rs::removed",
                "docs/A.md:1: stale reference to rust/deleted.rs",
            ]
        );
    }
}
