use pg_spawnd::record_file::{read_json, ReadError};
use pg_worker_core::run::{lifecycle, record, record_io::atomic_write_private};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{Read, Write},
    path::Path,
};

/// One deadline for the whole `record-publish` command: the journal wait, its retries and the
/// following vote update share it, and it ends before the caller's 10 s limit.
const PUBLISH_DEADLINE: std::time::Duration = std::time::Duration::from_secs(8);

/// Ask again while the journal lock stays held until `end`, so a finished run's record is not lost
/// to a busy host. Each attempt's own wait is cut at `end` by the caller's `publish`.
fn retry_busy_journal(
    end: std::time::Instant,
    mut publish: impl FnMut() -> std::io::Result<()>,
) -> std::io::Result<()> {
    loop {
        match publish() {
            Err(error)
                if error
                    .to_string()
                    .contains("lock not acquired before the deadline")
                    && std::time::Instant::now() < end =>
            {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            other => return other,
        }
    }
}

/// Follow saved completed runs until the leaf, refusing a repeated run ID.
fn follow_child(state: &Path, id: &str) -> Result<String, String> {
    let mut current = id.to_owned();
    let mut seen = HashSet::new();
    while seen.insert(current.clone()) {
        let path = record::run_dir(state, &current).map_err(|error| error.to_string())?;
        let row = crate::records::read_record_file(&path.join("record.json"))
            .map_err(|error| error.into_error_data().message.into_owned())?;
        if row["status"] != "completed"
            || row["child_run_id"].is_null()
            || row["child_run_id"] == ""
        {
            return Ok(current);
        }
        current = row["child_run_id"]
            .as_str()
            .filter(|child| record::valid_run_id(child))
            .ok_or("invalid writer continuation run id")?
            .to_owned();
    }
    Err(format!("cyclic writer continuation at {current}"))
}

const LIFECYCLE_USAGE: &str = concat!(
    "usage: pg-spawnd runs --changed-since CURSOR | runs --follow-child RUN_ID",
    " | record-publish [--cancellation-projection] | record-recover",
    " | reconcile-supervisors [RUN_ID|--probe]"
);

const REPLAY_USAGE: &str = "usage: PLANGRAPH_B16_BUNDLE=BUNDLE pg-spawnd replay-b16 OUTPUT.tsv";

/// Read one side of a bundle pair and validate the identity and TSV status field.
fn bundle_record(path: &Path, side: &str, id: &str) -> Result<Option<Value>, String> {
    match read_json(path) {
        Ok(row) if row["run_id"] == id && replay_state(&row).is_some() => Ok(Some(row)),
        Err(ReadError::Missing) => Ok(None),
        _ => Err(format!("invalid B16 {side} record for {id}")),
    }
}

/// Read a status that can occupy a single TSV field.
fn replay_state(row: &Value) -> Option<&str> {
    row["status"]
        .as_str()
        .filter(|status| !status.is_empty() && !status.contains(['\t', '\r', '\n']))
}

/// Project captured pairs using an isolated owner journal and write a state-only report.
fn replay_b16(bundle: &Path, report: &Path, out: &mut dyn Write) -> Result<(), String> {
    let owner_runs = bundle.join("owner/runs");
    let owner_state =
        tempfile::tempdir().map_err(|error| format!("B16 temporary journal: {error}"))?;
    let entries = fs::read_dir(bundle.join("dispatcher"))
        .map_err(|error| format!("B16 dispatcher directory: {error}"))?;
    let mut pairs = BTreeMap::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("B16 dispatcher entry: {error}"))?;
        let name = entry.file_name();
        let Some(id) = name.to_str().filter(|id| record::valid_run_id(id)) else {
            continue;
        };
        let Some(owner) = bundle_record(&owner_runs.join(id).join("record.json"), "owner", id)?
        else {
            continue;
        };
        let Some(dispatcher) = bundle_record(&entry.path().join("record.json"), "dispatcher", id)?
        else {
            continue;
        };
        let path = record::run_dir(owner_state.path(), id)
            .map_err(|error| error.to_string())?
            .join("record.json");
        lifecycle::publish(owner_state.path(), &path, &owner)
            .map_err(|error| format!("B16 owner journal for {id}: {error}"))?;
        let status = replay_state(&owner).expect("validated B16 owner state");
        pairs.insert(id.to_owned(), (status.to_owned(), dispatcher));
    }
    let project = crate::run_owner_client::View::replay_journal(owner_state.path())
        .map_err(|error| format!("B16 dispatcher projection: {error}"))?;
    let mut tsv = b"run_id\towner_state\tdispatcher_state\n".to_vec();
    let total = pairs.len();
    let mut terminal = 0;
    let mut running = 0;
    for (id, (owner, dispatcher)) in pairs {
        let dispatcher = project(dispatcher);
        terminal += usize::from(crate::run_owner_client::settled(&dispatcher));
        running += usize::from(dispatcher["status"] == "running");
        writeln!(
            tsv,
            "{id}\t{owner}\t{}",
            replay_state(&dispatcher).expect("projected B16 dispatcher state"),
        )
        .map_err(|error| error.to_string())?;
    }
    atomic_write_private(report, &tsv).map_err(|error| format!("B16 report: {error}"))?;
    writeln!(
        out,
        "B16 replay: {terminal} of {total} pairs terminal on the dispatcher side, {running} left running"
    )
    .map_err(|error| error.to_string())
}

/// Run or skip the offline replay before resolving live spawner state.
fn replay_command(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
        return writeln!(out, "{REPLAY_USAGE}").map_err(|error| error.to_string());
    }
    let Some(bundle) = std::env::var_os("PLANGRAPH_B16_BUNDLE").filter(|path| !path.is_empty())
    else {
        return writeln!(
            out,
            "B16 replay skipped: PLANGRAPH_B16_BUNDLE is unset or empty"
        )
        .map_err(|error| error.to_string());
    };
    let [report] = args else {
        return Err(REPLAY_USAGE.into());
    };
    replay_b16(Path::new(&bundle), Path::new(report), out)
}

/// Decode one bounded record passed from the compatibility CLI.
fn input_record() -> Result<Value, String> {
    const LIMIT: usize = 16 * 1024 * 1024;
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "record input failed")?;
    if bytes.len() > LIMIT {
        return Err("record input too large".into());
    }
    serde_json::from_slice(&bytes).map_err(|_| "invalid record JSON".into())
}

/// Reconcile available evidence and report an inconclusive result for unreadable inputs.
fn reconcile_supervisors(
    state: Option<&Path>,
    args: &[String],
    out: &mut dyn Write,
) -> Result<(), String> {
    let result = match args {
        [] => {
            if let Some(state) = state {
                crate::records::reconcile_supervisors(state);
            }
            Ok(())
        }
        [flag] if flag == "--probe" => {
            let gone = input_record().is_ok_and(|row| crate::records::supervisor_gone(&row));
            writeln!(out, "{gone}")
        }
        [id] if record::valid_run_id(id) => {
            let settled = state
                .and_then(|state| crate::records::read_local_record(state, id).ok())
                .filter(crate::runs::terminal)
                .unwrap_or(Value::Null);
            writeln!(out, "{settled}")
        }
        _ => return Err("usage: pg-spawnd reconcile-supervisors [RUN_ID|--probe]".into()),
    };
    result.map_err(|error| error.to_string())
}

/// Run a lifecycle operation against the host's configured state.
pub(crate) fn execute(verb: &str, args: &[String], out: &mut dyn Write) -> Result<(), String> {
    if verb == "replay-b16" {
        return replay_command(args, out);
    }
    let state = crate::state::resolve_state(None, |name| std::env::var_os(name));
    if verb == "reconcile-supervisors" {
        return reconcile_supervisors(state.ok().as_deref(), args, out);
    }
    let state = state?;
    let result = match (verb, args) {
        ("record-recover", []) => {
            lifecycle::recover(&state).map_err(|error| error.to_string())?;
            #[cfg(target_os = "linux")]
            pg_spawnd::external_run::recover(&state).map_err(|error| error.to_string())?;
            crate::records::reconcile_supervisors(&state);
            Ok(())
        }
        ("runs", [flag, cursor]) if flag == "--changed-since" => {
            let cursor = cursor.parse().map_err(|_| "invalid run lifecycle cursor")?;
            crate::records::reconcile_supervisors(&state);
            let page = lifecycle::page(&state, cursor).map_err(|error| error.to_string())?;
            writeln!(out, "{page}")
        }
        ("runs", [flag, id]) if flag == "--follow-child" => {
            writeln!(out, "{}", follow_child(&state, id)?)
        }
        ("record-publish", options)
            if options.is_empty() || options == ["--cancellation-projection"] =>
        {
            let value = input_record()?;
            let id = value["run_id"].as_str().ok_or("missing run id")?;
            let path = record::run_dir(&state, id).map_err(|error| error.to_string())?;
            let path = path.join("record.json");
            let end = std::time::Instant::now() + PUBLISH_DEADLINE;
            let published = if options.is_empty() {
                retry_busy_journal(end, || {
                    lifecycle::publish_before(&state, &path, &value, end)
                })
            } else {
                retry_busy_journal(end, || {
                    lifecycle::publish_cancellation_projection_before(&path, &value, end)
                })
            };
            // An ended run leaves no review waiting on the controller.
            if published.is_ok()
                && value["ended"].is_number()
                && !matches!(
                    value["status"].as_str(),
                    None | Some("running" | "queued" | "queue_claimed" | "dry_run")
                )
            {
                let _ = pg_worker_core::run::chain_record::refuse_waiting_before(
                    &state,
                    id,
                    "run ended before the review settled",
                    end,
                );
            }
            published
        }
        _ => return Err(LIFECYCLE_USAGE.into()),
    };
    result.map_err(|error| error.to_string())
}

#[cfg(test)]
mod retry_tests {
    use super::retry_busy_journal;
    use std::time::{Duration, Instant};

    /// A journal held past the old three-second wait is waited for, and the record then publishes.
    #[test]
    fn a_journal_held_past_three_seconds_still_takes_the_record() {
        let state = tempfile::tempdir().unwrap();
        let dir = state.path().join("run-lifecycle");
        std::fs::create_dir_all(&dir).unwrap();
        let held =
            pg_worker_core::lockfile::lock_for(&dir.join("lock"), Duration::from_secs(1)).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(3500));
            drop(held);
        });
        let path = state.path().join("runs/run-slow/record.json");
        let record = serde_json::json!({"run_id":"run-slow","run_kind":"native-codex","status":"completed","ended":1});
        let end = Instant::now() + Duration::from_secs(7);
        let done = retry_busy_journal(end, || {
            pg_worker_core::run::lifecycle::publish_before(state.path(), &path, &record, end)
        });
        release.join().unwrap();
        assert!(done.is_ok(), "{done:?}");
        assert!(path.exists());
    }

    /// A held journal lock is asked for again until the budget ends; any other error ends at once.
    #[test]
    fn a_busy_journal_is_retried_within_the_budget_and_other_errors_are_not() {
        let mut tries = 0;
        let done = retry_busy_journal(Instant::now() + Duration::from_secs(5), || {
            tries += 1;
            if tries < 3 {
                Err(std::io::Error::other(
                    "lock not acquired before the deadline",
                ))
            } else {
                Ok(())
            }
        });
        assert!(done.is_ok() && tries == 3);
        let mut tries = 0;
        let refused = retry_busy_journal(Instant::now() + Duration::from_secs(5), || {
            tries += 1;
            Err(std::io::Error::other("disk full"))
        });
        assert!(refused.is_err() && tries == 1);
        let mut tries = 0;
        let spent = retry_busy_journal(Instant::now(), || {
            tries += 1;
            Err(std::io::Error::other(
                "lock not acquired before the deadline",
            ))
        });
        assert!(spent.is_err() && tries == 1);
    }
}
