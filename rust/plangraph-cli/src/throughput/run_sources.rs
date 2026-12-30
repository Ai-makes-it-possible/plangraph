//! Diagnose the configured writer and quota inputs on each collector tick.
use super::runs::{roots, seconds, Inputs};
use super::Env;
use super::{
    read_input,
    sources::{Source, State},
};
use crate::feeder::quota::{observed, stamp_ns};
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

impl Inputs {
    /// Load readable tick inputs and retain coverage gaps alongside their measurements.
    pub(in crate::throughput) fn load_for_tick(
        env: &Env,
        repo: &str,
        cutoff: i64,
        quota_failed: bool,
    ) -> (Self, [Source; 3]) {
        const RECORDS: &str = "writer_records";
        const QUOTA: &str = "quota";
        let configured = |name| env.get(name).filter(|value: &&String| !value.is_empty());
        let mut inputs = Self::load_records(env, |_| true, true, |_| Ok(())).unwrap_or_default();
        let now = chrono::Utc::now().timestamp();
        inputs.index_native_sessions(now);
        let newest = inputs
            .writers()
            .filter_map(|run| seconds(&run["ended"]).or_else(|| seconds(&run["started"])))
            .max();
        let mut records = if roots(env).next().is_none() {
            Source::new(RECORDS, State::NotSet)
        } else if inputs.writers().next().is_none() {
            Source::new(RECORDS, State::Empty)
        } else {
            Source::aged(RECORDS, newest, cutoff, 86_400)
        };
        if inputs.record_errors > 0 && inputs.writers().next().is_none() {
            records.state = State::Unreadable;
            records.last = newest;
        }
        let quota = match configured("PLANGRAPH_THROUGHPUT_QUOTA") {
            None => Source::new(QUOTA, State::NotSet),
            Some(_) if quota_failed => Source::new(QUOTA, State::Unreadable),
            Some(path) => match read_input(Path::new(path)) {
                Ok(Value::Array(rows)) if rows.is_empty() => Source::new(QUOTA, State::Empty),
                Ok(Value::Array(rows)) => {
                    let newest = rows
                        .iter()
                        .filter_map(|row| stamp_ns(observed(row)?))
                        .filter_map(|ns| i64::try_from(ns.div_euclid(1_000_000_000)).ok())
                        .max();
                    inputs.quota = Some(Value::Array(rows));
                    Source::aged(QUOTA, newest, cutoff, 10_800)
                }
                _ => Source::new(QUOTA, State::Unreadable),
            },
        };
        let home = crate::env::home_from(std::env::var_os);
        let harness = home.as_ref().map_or_else(
            || {
                Source::new(
                    pg_worker_core::resource_history::harness::SOURCE,
                    State::NotSet,
                )
            },
            |home| super::run_sessions::load(&mut inputs, Path::new(home), env, repo, now),
        );
        (inputs, [records, quota, harness])
    }
}

/// Read one run folder's record, with its usage ledger when the collector asks for it.
pub(super) fn read_record(
    entry: &fs::DirEntry,
    include: &impl Fn(&Value) -> bool,
    with_usage: bool,
    mut ledger_failed: impl FnMut(String) -> Result<(), String>,
) -> Result<Option<(String, Value)>, String> {
    if !entry.file_type().map_err(|e| e.to_string())?.is_dir() {
        return Ok(None);
    }
    let path = entry.path().join("record.json");
    match fs::metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    }
    let mut record = read_input(&path)?;
    let id = record["run_id"]
        .as_str()
        .ok_or("writer record has no run ID")?
        .to_owned();
    if !include(&record) {
        return Ok(None);
    }
    if record["run_kind"] == "native-codex" {
        if record["origin_receipt"] == true || record["overflow_remote"] == true {
            return Ok(None);
        }
        if with_usage {
            match fs::read_to_string(entry.path().join("ledger.jsonl")) {
                Ok(log) => {
                    match log
                        .lines()
                        .map(serde_json::from_str)
                        .collect::<Result<Vec<_>, _>>()
                    {
                        Ok(attempts) => record["throughput_attempts"] = Value::Array(attempts),
                        Err(error) => ledger_failed(format!("invalid writer ledger: {error}"))?,
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => ledger_failed(e.to_string())?,
            }
        }
    }
    Ok(Some((id, record)))
}

/// Return the complete single-model measurement that can replace transcript usage.
pub(super) fn native_usage(run: &Value) -> Option<(&str, u64)> {
    let rows = run["throughput_attempts"].as_array()?;
    let model = rows.first()?["model"]
        .as_str()
        .filter(|model| !model.is_empty())?;
    let tokens = rows.iter().try_fold(0u64, |total, row| {
        if row["model"] != model {
            return None;
        }
        total.checked_add(row["tokens"].as_u64()?)
    })?;
    i64::try_from(tokens).ok()?;
    Some((model, tokens))
}

/// Use the latest record for each attempt start, including a running attempt up to the cutoff.
pub(super) fn writer_intervals(run: &Value, cutoff: i64) -> BTreeMap<i64, i64> {
    let mut attempts = BTreeMap::new();
    for attempt in run["throughput_attempts"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(std::iter::once(run))
    {
        if let Some(start) = seconds(&attempt["started"]) {
            let end = seconds(&attempt["ended"])
                .or_else(|| (attempt["status"] == "running").then_some(cutoff));
            if let Some(end) = end {
                attempts.insert(start, end);
            }
        }
    }
    attempts
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeSet;

    /// A readable witness survives a bad root, record, and usage ledger.
    #[test]
    fn telemetry_sessions_keeps_partial_native_witnesses() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("missing");
        for folder in ["good", "broken"] {
            fs::create_dir(root.path().join(folder)).unwrap();
        }
        fs::write(root.path().join("broken/record.json"), "{").unwrap();
        fs::write(
            root.path().join("good/record.json"),
            json!({"run_id":"fixture-run","run_kind":"native-codex","final_head":"fixture-head"})
                .to_string(),
        )
        .unwrap();
        fs::write(root.path().join("good/ledger.jsonl"), "{").unwrap();
        let paths = std::env::join_paths([missing.as_path(), root.path()]).unwrap();
        let env = Env::from([(
            "PLANGRAPH_THROUGHPUT_RUNS".into(),
            paths.into_string().unwrap(),
        )]);
        let page = Inputs::for_heads(&env, &BTreeSet::from(["fixture-head"])).unwrap();
        assert_eq!(page.writers().count(), 1);
        assert_eq!(page.record_errors, 2);
        let collected = Inputs::load_records(&env, |_| true, true, |_| Ok(())).unwrap();
        assert_eq!(collected.writers().count(), 1);
        assert_eq!(collected.record_errors, 3);
    }
}
