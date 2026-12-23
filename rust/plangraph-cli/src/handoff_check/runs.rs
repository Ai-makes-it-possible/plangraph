//! The spawner's run records, read only: those of this computer
//! (`<state>/runs/run-*/record.json`) and those of the computer that owns a run.

use super::hosts::Hosts;
use pg_worker_core::{
    run::{
        record::{RecordError, RunRecord},
        review_signal::is_origin_copy,
    },
    session_live::{exited, exited_stat, identities_life, record_life, start_time_of, Life},
};
use serde_json::Value;
use std::{collections::HashMap, fs, io, path::Path};

/// Separates the records in another computer's answer.
const PART: &str = "@@plangraph@@";

pub(super) struct Runs {
    pub rows: Vec<Value>,
    /// The run directories whose record cannot be read. While there are any, a run that is not
    /// found is unknown and the children of a role are not all known.
    pub unreadable: Vec<String>,
    /// There is no run directory to look in: a run that is named is unknown.
    pub absent: bool,
}

/// The id of a record without its `run-` prefix.
pub(super) fn short(row: &Value) -> &str {
    let id = row["run_id"].as_str().unwrap_or_default();
    id.strip_prefix("run-").unwrap_or(id)
}

impl Runs {
    pub fn load(state: &Path) -> Self {
        let mut runs = Self {
            rows: Vec::new(),
            unreadable: Vec::new(),
            absent: false,
        };
        let dir = state.join("runs");
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            // A computer that never ran a run has none.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                runs.absent = true;
                return runs;
            }
            Err(_) => {
                runs.unreadable.push(dir.display().to_string());
                return runs;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                runs.unreadable.push(dir.display().to_string());
                continue;
            };
            if !entry.file_name().to_string_lossy().starts_with("run-") {
                continue;
            }
            match RunRecord::read_path(entry.path().join("record.json")) {
                Ok(record) => runs.rows.push(record.to_value()),
                Err(RecordError::Unknown) => {}
                Err(_) => runs
                    .unreadable
                    .push(entry.file_name().to_string_lossy().into_owned()),
            }
        }
        runs
    }
}

fn claims_work(row: &Value) -> bool {
    matches!(row["status"].as_str(), Some("queued" | "running"))
}

/// What is known about a run. Its owner decides: the computer the record names is asked, and
/// only the processes of this computer are probed here.
pub(super) fn state_of(row: &Value, hosts: &Hosts) -> Life {
    if !claims_work(row) {
        return Life::Dead;
    }
    let host = row["host"].as_str().unwrap_or_default();
    if !hosts.is_local(host) {
        let id = row["run_id"].as_str().unwrap_or_default();
        return match on_host(hosts, host, id) {
            Some(found) => found
                .into_iter()
                .find(|(record, _)| record["run_id"] == id)
                .map_or(Life::Dead, |(_, life)| life),
            None => Life::Unknown,
        };
    }
    // A copy of a run that executes elsewhere proves nothing by itself.
    if is_origin_copy(row) {
        return Life::Unknown;
    }
    record_life(row, &exited)
}

/// The records of another computer whose run id starts with `id`, each with what that
/// computer's processes say; None when it cannot tell.
pub(super) fn on_host(hosts: &Hosts, host: &str, id: &str) -> Option<Vec<(Value, Life)>> {
    if !id.starts_with("run-") || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    let script = format!(
        r#"d="${{PLANGRAPH_SPAWN_STATE:-${{XDG_STATE_HOME:-$HOME/.local/state}}/plangraph}}/runs"
[ -d "$d" ] && [ -r "$d" ] || exit 9
for f in "$d"/{id}*/record.json; do
  [ -e "$f" ] || continue
  printf '\n{PART}\n'; cat "$f" || exit 9
done
printf '\n{PART}end\n'
if [ -d /proc/self ]; then echo proc; cat /proc/[0-9]*/stat 2>/dev/null; else echo noproc; fi
# A process that ended while it was listed is no failure of the question.
exit 0
"#
    );
    let answer = hosts.ask(host, &script)?;
    let (records, stats) = answer.split_once(&format!("\n{PART}end\n"))?;
    let proc = stats.starts_with("proc");
    let stats: HashMap<u32, &str> = stats
        .lines()
        .filter_map(|line| Some((line.split_whitespace().next()?.parse().ok()?, line)))
        .collect();
    let gone = |pid: u32| proc && stats.get(&pid).is_none_or(|stat| exited_stat(stat));
    let process = |pid: u32, start: u64| match stats.get(&pid) {
        _ if !proc => Life::Unknown,
        Some(stat) if start_time_of(stat) == Some(start.to_string()) => Life::Alive,
        _ => Life::Dead,
    };
    records
        .split(&format!("\n{PART}\n"))
        .filter(|text| !text.trim().is_empty())
        .map(|text| {
            let record: Value = serde_json::from_str(text.trim()).ok()?;
            let life = if claims_work(&record) {
                identities_life(&record, None, &gone, &process)
            } else {
                Life::Dead
            };
            Some((record, life))
        })
        .collect()
}
