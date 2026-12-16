use pg_worker_core::run::{lifecycle, record};
use serde_json::Value;
use std::{
    io::{Read, Write},
    path::Path,
};

const LIFECYCLE_USAGE: &str = concat!(
    "usage: pg-spawnd runs --changed-since CURSOR | record-publish | record-recover",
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
        ("record-publish", []) => {
            let value = input_record()?;
            let id = value["run_id"].as_str().ok_or("missing run id")?;
            let path = record::run_dir(&state, id).map_err(|error| error.to_string())?;
            lifecycle::publish(&state, &path.join("record.json"), &value)
        }
        _ => return Err(LIFECYCLE_USAGE.into()),
    };
    result.map_err(|error| error.to_string())
}
