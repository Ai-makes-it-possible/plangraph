use pg_worker_core::run::{lifecycle, record};
use serde_json::Value;
use std::io::{Read, Write};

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

/// Run a lifecycle operation against the host's configured state.
pub(crate) fn execute(verb: &str, args: &[String], out: &mut dyn Write) -> Result<(), String> {
    if matches!((verb, args), ("reconcile-supervisors", [flag]) if flag == "--probe") {
        return writeln!(out, "{}", crate::records::supervisor_gone(&input_record()?))
            .map_err(|error| error.to_string());
    }
    let state = crate::state::resolve_state(None, |name| std::env::var_os(name))?;
    let result = match (verb, args) {
        ("reconcile-supervisors", []) => {
            crate::records::reconcile_supervisors(&state);
            Ok(())
        }
        ("reconcile-supervisors", [id]) => {
            let row = crate::records::read_local_record(&state, id)
                .map_err(|error| error.into_error_data().message.into_owned())?;
            let settled = if crate::runs::terminal(&row) { row } else { Value::Null };
            writeln!(out, "{settled}")
        }
        ("record-recover", []) => {
            lifecycle::recover(&state).map_err(|error| error.to_string())?;
            #[cfg(target_os = "linux")]
            pg_spawnd::external_run::recover(&state).map_err(|error| error.to_string())?;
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
        _ => {
            return Err(
                "usage: pg-spawnd runs --changed-since CURSOR | record-publish | record-recover | reconcile-supervisors [RUN_ID|--probe]"
                    .into(),
            )
        }
    };
    result.map_err(|error| error.to_string())
}
