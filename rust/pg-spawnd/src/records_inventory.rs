use super::{read_local_record_at, supervisors, valid_item, valid_run_id, Path, Value};
use crate::native_writer_policy::may_hold_place;
use pg_worker_core::writer_start::{self, Unbuilt};

/// Iterate durable run record paths without materializing the run inventory.
pub(crate) fn run_record_paths(state: &Path) -> impl Iterator<Item = std::path::PathBuf> {
    ownership_paths(state)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
}

/// List run record paths while preserving directory and per-entry read errors.
fn ownership_paths(
    state: &Path,
) -> std::io::Result<impl Iterator<Item = std::io::Result<std::path::PathBuf>>> {
    let entries = match std::fs::read_dir(state.join("runs")) {
        Ok(entries) => Some(entries),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    Ok(entries
        .into_iter()
        .flatten()
        .filter_map(|entry| match entry {
            Ok(e) if e.file_name().to_string_lossy().starts_with("run-") => {
                Some(Ok(e.path().join("record.json")))
            }
            Ok(_) => None,
            Err(error) => Some(Err(error)),
        }))
}

/// Settle abandoned local supervisors before the daemon starts taking requests.
pub(crate) fn reconcile_supervisors(state: &Path) {
    let mut paths: Vec<_> = run_record_paths(state).collect();
    paths.sort_unstable();
    for path in paths {
        let _ = read_local_record_at(state, &path);
    }
}

/// Read local records after settling abandoned supervisors for admission and ps.
pub(crate) fn list_runs(state: &Path) -> Vec<Value> {
    listed_runs(state, Listing::All, |path, raw| {
        Some(supervisors::refresh(state, path, raw))
    })
    .unwrap_or_default()
}

/// The records that can hold a writer place by the rule of admission, for a display: read
/// without finishing any, so a run whose supervisor has exited is left out and stays on disk as
/// it is. The records are sorted out before they are read in full, so a run that is published as
/// `running` in between is missed; admission itself counts with `list_runs`.
pub(crate) fn read_open_runs(state: &Path) -> Vec<Value> {
    listed_runs(state, Listing::Open, |path, raw| {
        (!supervisors::abandoned(path, &raw)).then_some(raw)
    })
    .unwrap_or_default()
}

/// Which records a listing gives, and whether one that cannot be judged refuses it.
#[derive(Clone, Copy, PartialEq)]
enum Listing {
    All,
    Checked,
    Open,
}

/// The paths of the records that have to be read in full for a place count. Every record is
/// read for its status and end alone, several files at once, so that ended runs cost little.
fn open_only(paths: Vec<std::path::PathBuf>) -> Vec<std::path::PathBuf> {
    let readers = std::thread::available_parallelism().map_or(1, usize::from);
    let share = paths.len().div_ceil(readers.min(8)).max(1);
    std::thread::scope(|scope| {
        let parts: Vec<_> = paths
            .chunks(share)
            .map(|part| scope.spawn(|| part.iter().filter(|path| may_be_open(path))))
            .collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().expect("a record reader"))
            .cloned()
            .collect()
    })
}

/// Whether the record at `path` may hold a place. Where its two words cannot be read, the full
/// read decides.
fn may_be_open(path: &Path) -> bool {
    #[derive(serde::Deserialize)]
    struct Head {
        #[serde(default)]
        status: Value,
        #[serde(default)]
        ended: Value,
    }
    let head = pg_spawnd::record_file::read_bytes(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Head>(&bytes).ok());
    head.is_none_or(|head| {
        may_hold_place(&serde_json::json!({"status":head.status,"ended":head.ended}))
    })
}

/// Read ownership records for admission, refusing if any run cannot be judged.
pub(crate) fn checked_runs(state: &Path) -> Result<Vec<Value>, String> {
    listed_runs(state, Listing::Checked, |path, raw| {
        Some(supervisors::refresh(state, path, raw))
    })
}

/// The builds still to come of the writers on this computer, beside the run `own` that is
/// about to take its drives, or the refusal that names a record which cannot be read: it may
/// be a writer's, so it is not left out. A record that names no drive yet is a start in
/// progress; `own` counts it only when it started earlier, by time and then run id, so that of
/// two starts at once the earlier one goes on.
pub(crate) fn unbuilt_writers(state: &Path, own: Option<&Value>) -> Result<Vec<Unbuilt>, String> {
    let runs = listed_runs(state, Listing::Checked, |path, raw| {
        (!supervisors::abandoned(path, &raw)).then_some(raw)
    })
    .map_err(|record| format!("disk_low: run record {record} cannot be read"))?;
    let order = |run: &Value| {
        let started = run["started"].as_f64().unwrap_or(0.0);
        (
            started,
            run["run_id"].as_str().unwrap_or_default().to_owned(),
        )
    };
    let own = own.map(order);
    let here = |run: &&Value| {
        own.as_ref().is_none_or(|(_, id)| run["run_id"] != **id)
            && run["origin_receipt"] != true
            && run["overflow_remote"] != true
    };
    let counted = |run: &Value| {
        let to_come = writer_start::build_to_come(
            run["role"].as_str().unwrap_or_default(),
            run["run_kind"].as_str().unwrap_or_default(),
            run["status"].as_str().unwrap_or_default(),
            &run["first_check_ended"],
            &run["fast_checks"],
            &run["cwd"],
            &run["cargo_build"],
        )?;
        let starting = to_come == Unbuilt::default();
        let later = own.as_ref().is_some_and(|own| {
            let (started, id) = order(run);
            started
                .total_cmp(&own.0)
                .then_with(|| id.cmp(&own.1))
                .is_gt()
        });
        (!(starting && later)).then_some(to_come)
    };
    Ok(runs.iter().filter(here).filter_map(counted).collect())
}

/// Require a recorded end and release of worktree and process ownership before restart.
pub(crate) fn idle_for_restart(state: &Path) -> bool {
    use pg_spawnd::record_file::{read_json, ReadError};
    ownership_paths(state).is_ok_and(|mut paths| {
        paths.all(|path| {
            path.is_ok_and(|path| match read_json(&path) {
                Ok(row) => {
                    let directory = path.parent().and_then(Path::file_name);
                    row["run_id"].as_str().is_some_and(|id| {
                        valid_run_id(id) && directory == Some(std::ffi::OsStr::new(id))
                    }) && crate::run_owner_client::settled(&row)
                        && pg_worker_core::run_finished(&row).unwrap_or(false)
                }
                Err(ReadError::Missing) => true,
                Err(_) => false,
            })
        })
    })
}

/// Project the records that `settle` keeps, preserving read failures for ownership callers.
fn listed_runs(
    state: &Path,
    listing: Listing,
    settle: impl Fn(&Path, Value) -> Option<Value>,
) -> Result<Vec<Value>, String> {
    use pg_spawnd::record_file::{read_json, ReadError};
    let strict = listing == Listing::Checked;
    let mut paths: Vec<_> = if strict {
        ownership_paths(state)
            .map_err(|_| "runs directory")?
            .collect::<Result<_, _>>()
            .map_err(|_| "runs directory entry")?
    } else {
        run_record_paths(state).collect()
    };
    paths.sort_unstable();
    if listing == Listing::Open {
        paths = open_only(paths);
    }
    let mut runs = Vec::new();
    for path in paths {
        let directory = path.parent().expect("path names a run record");
        let id = directory
            .file_name()
            .expect("run directory name")
            .to_string_lossy();
        let raw = match read_json(&path) {
            Ok(row)
                if row["run_id"]
                    .as_str()
                    .is_some_and(|run| !strict || (run == id && valid_run_id(run))) =>
            {
                row
            }
            Err(ReadError::Missing) => continue,
            _ if !strict => continue,
            _ => return Err(id.into_owned()),
        };
        let Some(mut record) = settle(&path, raw) else {
            continue;
        };
        for (source, dest) in [("parent_session", "parent_session"), ("item", "item_key")] {
            if (dest == "item_key" && record[dest].is_null())
                || (dest != "item_key" && record.get(dest).is_none())
            {
                if let Some(value) = record["completion"].get(source).cloned() {
                    if dest != "item_key" || value.as_str().is_some_and(valid_item) {
                        record[dest] = value;
                    }
                }
            }
        }
        if directory.join("parent.delivered").exists() {
            record["_completion_acknowledged"] = true.into();
        }
        runs.push(record);
    }
    runs.sort_by(|a, b| {
        b["started"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["started"].as_f64().unwrap_or(0.0))
    });
    Ok(runs)
}

#[cfg(all(test, target_os = "linux"))]
#[path = "records_inventory_tests.rs"]
mod tests;
