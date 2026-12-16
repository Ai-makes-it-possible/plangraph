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

pub(crate) fn execute(verb: &str, args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let state = crate::state::resolve_state(None, |name| std::env::var_os(name))?;
    let result = match (verb, args) {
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
        ("runs", [flag, id]) if flag == "--follow-child" => {
            writeln!(out, "{}", follow_child(&state, id)?)
        }
        ("record-publish", options)
            if options.is_empty() || options == ["--cancellation-projection"] =>
        {
            let mut bytes = Vec::new();
            let mut stdin = std::io::stdin().take(16 * 1024 * 1024 + 1);
            stdin
                .read_to_end(&mut bytes)
                .map_err(|_| "record input failed")?;
            if bytes.len() > 16 * 1024 * 1024 {
                return Err("record input too large".into());
            }
            let value: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid record JSON")?;
            let id = value["run_id"].as_str().ok_or("missing run id")?;
            let path = record::run_dir(&state, id).map_err(|error| error.to_string())?;
            let path = path.join("record.json");
            if options.is_empty() {
                lifecycle::publish(&state, &path, &value)
            } else {
                lifecycle::publish_cancellation_projection(&path, &value)
            }
        }
        _ => {
            return Err(
                "usage: pg-spawnd runs --changed-since CURSOR | runs --follow-child RUN_ID | record-publish | record-recover"
                    .into(),
            )
        }
    };
    result.map_err(|error| error.to_string())
}
