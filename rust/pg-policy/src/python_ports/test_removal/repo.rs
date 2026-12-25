//! Read committed test sources, their diffs and the parity tables.

use super::{inventory, table, table::Row, Inherited, Inventory, TABLES};
use pg_worker_core::git::git_bytes;
use std::path::Path;

pub(super) struct Repo<'a>(pub &'a Path);

impl Repo<'_> {
    pub fn text(&self, args: &[&str]) -> Result<String, String> {
        let bytes = git_bytes(self.0, args).map_err(|error| format!("{args:?}: {error}"))?;
        String::from_utf8(bytes).map_err(|_| format!("{args:?}: output is not UTF-8"))
    }

    /// The text of a committed regular file, `None` when the path is absent.
    pub fn file(&self, rev: &str, path: &str) -> Result<Option<String>, String> {
        let entry = self.text(&["--literal-pathspecs", "ls-tree", "-z", rev, "--", path])?;
        if entry.is_empty() {
            return Ok(None);
        }
        if !entry.starts_with("100") {
            return Err(format!("{rev}:{path}: not a regular file"));
        }
        self.text(&["cat-file", "blob", &format!("{rev}:{path}")])
            .map(Some)
    }

    /// Changed Python paths as `(old, new)`, following renames.
    pub fn changes(&self, old: &str, new: &str) -> Result<Vec<(String, Option<String>)>, String> {
        let raw = self.text(&[
            "diff",
            "--name-status",
            "-M",
            "-z",
            "--no-ext-diff",
            old,
            new,
            "--",
            "*.py",
        ])?;
        let mut fields = raw.split_terminator('\0');
        let mut changes = Vec::new();
        while let Some(status) = fields.next() {
            let path = fields.next().ok_or("truncated diff")?.to_owned();
            match status.chars().next() {
                Some('A') => {}
                Some('D') => changes.push((path, None)),
                Some('R') => {
                    let target = fields.next().ok_or("truncated rename")?.to_owned();
                    changes.push((path, Some(target)));
                }
                _ => changes.push((path.clone(), Some(path))),
            }
        }
        Ok(changes)
    }

    pub fn renamed(&self, from: &str, to: &str, path: &str) -> Result<String, String> {
        Ok(self
            .changes(from, to)?
            .into_iter()
            .find(|(old, new)| old == path && new.is_some())
            .and_then(|(_, new)| new)
            .unwrap_or_else(|| path.to_owned()))
    }

    /// Parametrization imposed by the `conftest.py` files above a path.
    pub fn inherited(&self, rev: &str, path: &str) -> Result<Inherited, String> {
        let mut scope = Inherited::default();
        let parts: Vec<_> = path.split('/').collect();
        let mut sources = Vec::new();
        for depth in 0..parts.len() {
            let conftest = [&parts[..depth], &["conftest.py"]].concat().join("/");
            if conftest == path {
                continue;
            }
            if let Some(text) = self.file(rev, &conftest)? {
                scope = inventory::parse(&text, &scope)
                    .map_err(|error| format!("{conftest}: {error}"))?
                    .provides;
                sources.push(scope.source.clone());
            }
        }
        scope.source = sources.join("\n");
        Ok(scope)
    }

    pub fn inventory(&self, rev: &str, path: &str) -> Result<Option<Inventory>, String> {
        let Some(text) = self.file(rev, path)? else {
            return Ok(None);
        };
        inventory::parse(&text, &self.inherited(rev, path)?)
            .map(Some)
            .map_err(|error| format!("{path} at {rev}: {error}; its cases cannot be enumerated"))
    }

    /// Every row of every live table at a commit.
    pub fn rows(&self, rev: &str) -> Result<Vec<Row>, String> {
        let listing = self.text(&["ls-tree", "-z", "--name-only", rev, "--", TABLES])?;
        let mut rows = Vec::new();
        for path in listing.split_terminator('\0') {
            if !path.ends_with(".tsv") {
                continue;
            }
            let text = self.file(rev, path)?.ok_or("table vanished")?;
            rows.extend(table::parse(path, &text)?);
        }
        Ok(rows)
    }

    /// The commit's Rust target, or why it does not resolve.
    pub fn target(&self, rev: &str, row: &Row) -> Result<(), String> {
        let Some((path, test, case)) = row.target() else {
            return Ok(());
        };
        let source = match path.ends_with(".rs") {
            true => self.file(rev, path)?,
            false => None,
        };
        let source =
            source.ok_or_else(|| format!("{path} is not a committed Rust source at {rev}"))?;
        table::verify(&source, test, case).map_err(|error| format!("{path} at {rev} {error}"))
    }
}

/// Python files the existing commit gate protects as tests.
pub(super) fn protected(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.ends_with(".py")
        && (crate::python_ports::test_file(path)
            || path.split('/').any(|segment| segment == "test")
            || name.contains(".test.")
            || name.contains(".spec."))
}

/// Whether pytest collects this filename by default.
pub(super) fn collected(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.starts_with("test_") || name.ends_with("_test.py")
}
