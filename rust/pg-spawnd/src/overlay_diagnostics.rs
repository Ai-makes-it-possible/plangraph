//! One row per evaluated health overlay, for the shadow review. It never changes a plan.

use pg_worker_core::{lockfile, run::record_io};
use serde_json::Value;
use std::{io, path::Path, time::Duration};

const LOCK_BUDGET: Duration = Duration::from_secs(1);

/// Append `row` to the day's journal under the state directory. A failure is one line on the
/// daemon's error output: routing does not depend on its diagnostics.
pub(crate) fn append_decision(state: &Path, now: i64, row: &Value) {
    if write(state, now, row).is_err() {
        eprintln!("health: decision journal not written");
    }
}

fn write(state: &Path, now: i64, row: &Value) -> io::Result<()> {
    let directory = state.join("health-overlay");
    let regular = |path: &Path, is_directory| {
        crate::evidence::regular(path, is_directory)
            .map_err(|_| io::Error::other("not a regular journal path"))
    };
    regular(&directory, true)?;
    record_io::ensure_private_dir(&directory)?;
    let lock = directory.join("decisions.lock");
    regular(&lock, false)?;
    let _guard = lockfile::lock_private(&lock, LOCK_BUDGET)
        .map_err(|_| io::Error::other("journal lock unavailable"))?;
    let day = chrono::DateTime::from_timestamp(now, 0)
        .ok_or_else(|| io::Error::other("no such day"))?
        .format("%Y%m%d");
    let file = directory.join(format!("decisions-{day}.jsonl"));
    regular(&file, false)?;
    record_io::append_private_whole(&file, format!("{row}\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_write_costs_its_own_row_only() {
        let state = tempfile::tempdir().unwrap();
        record_io::end_next_row_after(5);
        for turn in 1..=2 {
            append_decision(
                state.path(),
                1_800_000_000,
                &serde_json::json!({"ts": turn}),
            );
        }
        let journals: Vec<_> = std::fs::read_dir(state.path().join("health-overlay"))
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("decisions-")
            })
            .collect();
        assert_eq!(journals.len(), 1, "{journals:?}");
        let text = std::fs::read_to_string(journals[0].path()).unwrap();
        assert_eq!(text, "{\"ts\"\n{\"ts\":2}\n");
    }
}
