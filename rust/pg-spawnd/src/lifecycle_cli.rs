use pg_worker_core::run::{lifecycle, record};
use serde_json::Value;
use std::{
    collections::HashSet,
    io::{Read, Write},
    path::Path,
};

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
            crate::records::reap::reap(&state)
                .map_err(|error| error.into_error_data().message.into_owned())?;
            Ok(())
        }
        ("runs", [flag, cursor]) if flag == "--changed-since" => {
            let cursor = cursor.parse().map_err(|_| "invalid run lifecycle cursor")?;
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
            if options.is_empty() {
                lifecycle::publish(&state, &path, &value)
            } else {
                lifecycle::publish_cancellation_projection(&path, &value)
            }
        }
        _ => return Err(LIFECYCLE_USAGE.into()),
    };
    result.map_err(|error| error.to_string())
}
