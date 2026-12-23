//! Resolve the Rust test and case a parity row names, in one committed revision.
use super::table::Row;
use pg_worker_core::rust_test_inventory;

const MARKER: &str = "// parity-case:";

/// `source` is the text of the row's Rust file, or nothing when the revision has no such file.
pub(super) fn resolve(row: &Row, source: Option<&str>) -> Result<(), String> {
    let path = &row.rust_path;
    let source = source.ok_or_else(|| format!("the Rust file {path} does not exist"))?;
    let tests = rust_test_inventory::tests(source).map_err(|error| format!("{path}: {error}"))?;
    let mut named = tests.iter().filter(|test| test.name == row.rust_test);
    let (Some(test), None) = (named.next(), named.next()) else {
        return Err(format!(
            "{path} has no Rust test (or more than one) named {}",
            row.rust_test
        ));
    };
    let marks = source
        .lines()
        .skip(test.first_line.saturating_sub(1))
        .take(test.last_line + 1 - test.first_line)
        .filter_map(|line| line.split_once(MARKER))
        .filter(|(_, label)| label.trim() == row.rust_case)
        .count();
    if marks != 1 {
        return Err(format!(
            "{path}::{} needs exactly one `{MARKER} {}` line and has {marks}",
            row.rust_test, row.rust_case
        ));
    }
    Ok(())
}
