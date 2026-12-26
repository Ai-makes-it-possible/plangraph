//! Project probe ages onto the installed read-only review route.
use crate::{adapter, run_query_cli, state};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::{collections::BTreeMap, ffi::OsString, io::Write, path::Path, process::Stdio};

/// Match only JSON review routes, leaving the compatibility CLI's other forms alone.
pub(super) fn requested(args: &[OsString]) -> bool {
    run_query_cli::command(args) == Some("route")
        && option(args, "--role") == Some("review")
        && args.iter().any(|arg| arg == "--json")
        && !args.iter().any(|arg| arg == "--help" || arg == "-h")
}

/// Read the plain or equals form of an option without changing the adapter arguments.
fn option<'a>(args: &'a [OsString], name: &str) -> Option<&'a str> {
    args.iter().enumerate().rev().find_map(|(index, arg)| {
        if arg == name {
            return args.get(index + 1)?.to_str();
        }
        let (flag, value) = arg.to_str()?.split_once('=')?;
        (flag == name).then_some(value)
    })
}

/// Run the existing route and annotate its successful output with local observations.
pub(super) fn route(args: &[OsString], out: &mut dyn Write) -> Result<i32, String> {
    let display = |error: crate::errors::ToolError| error.into_error_data().message.into_owned();
    let mut cmd = adapter::command(false).map_err(display)?;
    let output = cmd
        .args(args)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| e.to_string())?;
    let code = output.status.code().unwrap_or(1);
    if code != 0 {
        out.write_all(&output.stdout).map_err(|e| e.to_string())?;
        return Ok(code);
    }
    let mut plan: Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let now = pg_worker_core::run::finalize::now();
    let observed = state::resolve_state(option(args, "--state"), |key| std::env::var_os(key))
        .and_then(|state| annotate(&state, &mut plan, now));
    if let Err(error) = observed {
        plan["probe_evidence_error"] = json!(error);
    }
    writeln!(out, "{plan}").map_err(|e| e.to_string())?;
    Ok(0)
}

/// Preserve the adapter's scoped timestamps and fill ordinary model probe ages from the store.
fn annotate(state: &Path, plan: &mut Value, now: f64) -> Result<(), String> {
    let models: BTreeMap<String, String> = plan["legs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|leg| Some((leg["id"].as_str()?.into(), leg["model"].as_str()?.into())))
        .collect();
    let Some(rows) = plan["candidates"].as_array_mut() else {
        return Ok(());
    };
    let samples = read(state, &models, now)?;
    for row in rows {
        let stamp = row["last_probe_at"].as_f64().or_else(|| {
            let model = models.get(row["leg"].as_str()?)?;
            samples.get(model).copied()
        });
        if let Some(stamp) = stamp.filter(|stamp| stamp.is_finite() && *stamp <= now) {
            row["last_probe_at"] = json!(stamp);
            row["probe_age_seconds"] = json!(now - stamp);
        }
    }
    Ok(())
}

/// Read one unscoped result per eligible model. Route previews never create a database.
fn read(
    state: &Path,
    models: &BTreeMap<String, String>,
    now: f64,
) -> Result<BTreeMap<String, f64>, String> {
    let path = state.join("leg-state.sqlite");
    match std::fs::metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(error.to_string()),
        Ok(_) if models.is_empty() => return Ok(BTreeMap::new()),
        Ok(_) => (),
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    let mut query = db.prepare(
        "SELECT leg_key,max(ts) FROM leg_events WHERE ts<=?1 AND account IS NULL AND combo IS NULL
         AND source IN ('provider-probe','liveness-probe','review-liveness-probe','probe_failed_leg_serving')
         AND leg_key IN (SELECT value FROM json_each(?2)) GROUP BY leg_key",
    ).map_err(|e| e.to_string())?;
    let keys = json!(models.values().collect::<Vec<_>>()).to_string();
    let rows = query
        .query_map((now, keys), |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>()
        .map_err(|e| e.to_string())
}
