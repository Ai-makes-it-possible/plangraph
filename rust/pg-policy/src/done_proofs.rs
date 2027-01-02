//! Refuse `Plan-Item` for an item whose done points are not all proved.
//!
//! The rule itself is `pg_worker_core::done_proofs`; this is its gate command. No network is used.

use pg_worker_core::done_proofs;
use std::path::Path;

/// Refusals for the range; warnings are printed and refuse nothing.
pub(super) fn check(base: &str, head: &str) -> Result<Vec<String>, String> {
    let report = done_proofs::check(Path::new("."), base, head)?;
    for warning in &report.warnings {
        println!("warning: {warning}");
    }
    Ok(report.refusals)
}

/// `--done-proofs BASE HEAD`.
pub(super) fn run(args: &[String]) -> Result<Vec<String>, String> {
    let [base, head] = args else {
        return Err("--done-proofs needs BASE HEAD".into());
    };
    check(base, head)
}

/// `--done-proofs-draft KEY`: print the proof file that the writer fills in.
pub(super) fn print_draft(args: &[String]) -> Result<Vec<String>, String> {
    let [key] = args else {
        return Err("--done-proofs-draft needs KEY".into());
    };
    let (items, _) = done_proofs::snapshot()?;
    let items = items.ok_or("no Keeper snapshot is available")?;
    let done = items
        .iter()
        .find(|item| item["key"].as_str() == Some(key))
        .and_then(|item| item["done_criteria"].as_str())
        .ok_or_else(|| format!("{key}: not in the Keeper snapshot or without a done text"))?;
    print!("{}", done_proofs::draft(key, done));
    Ok(vec![])
}
