//! Read the fleet collector and merge its observations for the Rust CLI.
use std::{io::Write, time::Duration};

/// List each run once. Keep the collector's SSH bounds and host diagnostics.
pub(crate) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    const USAGE: &str = "usage: pg-spawnd ps [--state PATH] [--local | --all-hosts]";
    let mut args = args.iter().map(String::as_str);
    let mut state = None;
    let mut scope = None;
    while let Some(flag) = args.next() {
        match flag {
            "--state" if state.is_none() => state = Some(args.next().ok_or(USAGE)?),
            "--local" | "--all-hosts" if scope.is_none() => scope = Some(flag),
            "--help" | "-h" => return writeln!(out, "{USAGE}").map_err(|e| e.to_string()),
            _ => return Err(USAGE.into()),
        }
    }
    let state = crate::state::resolve_state(state, |key| std::env::var_os(key))?;
    let argv = ["ps"].into_iter().chain(scope).map(str::to_owned).collect();
    let listing = crate::placement::run(&state, argv, Duration::from_secs(60), false)
        .map_err(|error| error.into_error_data().message.into_owned())?;
    let mut result: serde_json::Value =
        serde_json::from_str(&listing).map_err(|_| "invalid run listing")?;
    let rows = result["runs"].as_array_mut().ok_or("ps missing runs")?;
    pg_worker_core::run::roster::deduplicate(rows);
    writeln!(out, "{result}").map_err(|error| error.to_string())
}
