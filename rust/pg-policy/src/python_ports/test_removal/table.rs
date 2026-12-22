//! Load live, committed test-parity rows and validate their Rust targets.
use super::{changes, read_blob, rust_tests, Range, Removed, UNREADABLE};
use std::{collections::BTreeMap, path::Path};

const DIRECTORY: &str = "docs/test-parity/";
const HEADER: &str =
    "python_path\tpython_test\tpython_case\trust_path\trust_test\trust_case\tdecision\treason";

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Key {
    pub path: String,
    pub test: String,
    pub case: String,
}

impl std::fmt::Display for Key {
    /// Format diagnostics using the original pytest case key.
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "{}::{} [{}]", self.path, self.test, self.case)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Row {
    rust_path: String,
    rust_test: String,
    rust_case: String,
    decision: String,
    reason: String,
}

pub(super) type Tables = BTreeMap<(String, Key), Row>;

/// Require a path that resolves inside the repository Git tree.
fn relative(path: &str) -> bool {
    !path.contains(['\\', ':']) && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// Decode the header and eight unquoted fields of a direct-child table.
fn parse(path: &str, source: &str, tables: &mut Tables) -> Result<(), String> {
    if !source.ends_with('\n') || source.contains('\r') {
        return Err(format!("{path}: expected UTF-8 with LF lines"));
    }
    let mut lines = source.lines();
    if lines.next() != Some(HEADER) {
        return Err(format!("{path}: invalid parity table header"));
    }
    for (index, line) in lines.enumerate() {
        let fields: Vec<_> = line.split('\t').collect();
        let [python_path, test, case, rust_path, rust_test, rust_case, decision, reason] =
            fields.as_slice()
        else {
            return Err(format!(
                "{path}:{}: expected eight parity fields",
                index + 2
            ));
        };
        let key = Key {
            path: (*python_path).into(),
            test: (*test).into(),
            case: (*case).into(),
        };
        if fields
            .iter()
            .any(|value| value.trim().is_empty() || value.trim() != *value)
            || !relative(python_path)
            || !(rust_path == &"UNREACHABLE" || relative(rust_path) && rust_path.ends_with(".rs"))
        {
            return Err(format!("{path}:{}: invalid fields for {key}", index + 2));
        }
        let row = Row {
            rust_path: (*rust_path).into(),
            rust_test: (*rust_test).into(),
            rust_case: (*rust_case).into(),
            decision: (*decision).into(),
            reason: (*reason).into(),
        };
        if tables.insert((path.into(), key.clone()), row).is_some() {
            return Err(format!("{path}: duplicate parity row for {key}"));
        }
    }
    Ok(())
}

/// Read one live table, if present in this immutable tree.
fn load(root: &Path, revision: &str, path: &str) -> Result<Tables, String> {
    let mut tables = BTreeMap::new();
    if let Some(source) = read_blob(root, revision, path)? {
        parse(path, &source, &mut tables)?;
    }
    Ok(tables)
}

/// Read only added or edited direct-child tables, once for the whole range.
pub(super) fn changed(root: &Path, base: &str, head: &str) -> Result<Tables, String> {
    let mut result = Tables::new();
    for change in changes(root, base, head)? {
        let Some(item) = change
            .new
            .strip_prefix(DIRECTORY)
            .and_then(|path| path.strip_suffix(".tsv"))
            .filter(|name| !name.contains('/'))
        else {
            continue;
        };
        let tip = load(root, head, &change.new)?;
        if tip.is_empty() {
            continue;
        }
        if item.is_empty()
            || !item
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(format!("{}: invalid parity item key", change.new));
        }
        let prior = load(root, base, &change.old)?;
        result.extend(
            tip.into_iter()
                .filter(|(identity, row)| prior.get(identity) != Some(row)),
        );
    }
    Ok(result)
}

/// Resolve the disposition against the same head that owns the committed row.
pub(super) fn verify(root: &Path, revision: &str, key: &Key, row: &Row) -> Result<(), String> {
    if row.rust_path == "UNREACHABLE" {
        if key.case == UNREADABLE {
            return Err("UNREADABLE requires an active Rust test target".into());
        }
        return if row.rust_test == "-" && row.rust_case == "-" {
            Ok(())
        } else {
            Err("UNREACHABLE needs '-' test and case fields".into())
        };
    }
    let source = read_blob(root, revision, &row.rust_path)?
        .ok_or_else(|| format!("{revision}: missing Rust file {}", row.rust_path))?;
    rust_tests::enclosing_modules(root, revision, &row.rust_path)?;
    rust_tests::verify(&source, &row.rust_test, &row.rust_case)
        .map_err(|error| format!("{revision}: {}: {error}", row.rust_path))
}
/// Check attributed removals against the evidence committed at the range tip.
pub(super) fn validate(range: &Range<'_>, mut removed: Removed) -> Result<Vec<String>, String> {
    let mut diagnostics = Vec::new();
    for ((path, key), row) in changed(range.root, range.base, range.head)? {
        let Some(removal) = removed.remove(&key) else {
            diagnostics.push(format!(
                "FAIL {}: {path}: {key}: unknown or duplicate removed Python case",
                range.head
            ));
            continue;
        };
        if let Err(error) = verify(range.root, range.head, &key, &row) {
            diagnostics.push(format!("FAIL {}: {path}: {key}: {error}", removal.revision));
        }
    }
    diagnostics.extend(
        removed.into_iter().map(|(key, removal)| {
            format!("FAIL {}: missing parity row for {key}", removal.revision)
        }),
    );
    Ok(diagnostics)
}
