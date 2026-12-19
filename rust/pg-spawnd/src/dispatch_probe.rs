//! Admission for compatibility probes.

use crate::{
    dispatch_transport,
    errors::{RefusalKind, ToolError},
    leg_ref::{AdapterCatalog, LegCatalog},
    placement::{boolean, parameter, run, strings, Args},
};
use serde_json::Value;
use std::{path::Path, time::Duration};

#[path = "dispatch_probe/scope.rs"]
mod scope;
pub(crate) use scope::select_scope;

/// Only the bundled probe runner consumes the Rust scope before scheduling.
pub(crate) fn bundled_scope() -> bool {
    std::env::var_os("PG_SPAWND_ADAPTER").is_none()
}

/// The legacy reviewer scheduler cannot accept an admitted scope.
pub(crate) fn review_sweep_refused() -> ToolError {
    let code = pg_worker_core::routing_policy::GATEWAY_TRANSPORT_DISABLED;
    ToolError::Refused {
        kind: RefusalKind::LegBinding(code),
        message: format!("{code}: reviewer sweep requires an admitted probe scope"),
        legs: vec![],
    }
}

/// Project the legacy default writer scope to individually admitted probe targets.
pub(crate) fn writer_pins(state: &Path, explicit: &[&str]) -> Result<Vec<String>, ToolError> {
    let request = [
        "route",
        "--role",
        "implement",
        "--card",
        "{\"estimate_tokens\":1000}",
        "--writer-snapshot",
        "--json",
    ];
    let text = run(
        state,
        request.into_iter().map(str::to_owned).collect(),
        Duration::from_secs(30),
        false,
    )?;
    let plan: Value =
        serde_json::from_str(&text).map_err(|_| parameter("invalid writer probe scope"))?;
    let Some(scope) = plan["work_mode_writer_legs"].as_array() else {
        return Err(parameter("writer probe scope unavailable"));
    };
    let catalog = AdapterCatalog::new(state).legs()?;
    let routed =
        std::iter::once(&plan["first_leg"]).chain(plan["legs"].as_array().into_iter().flatten());
    let now = pg_worker_core::run::finalize::now();
    let mut admitted = Vec::new();
    for row in scope {
        let id = row["id"]
            .as_str()
            .ok_or_else(|| parameter("invalid writer probe leg"))?;
        if explicit.contains(&id) || dispatch_transport::reference(id).is_err() {
            continue;
        }
        let mut bindings = catalog.iter().filter(|leg| leg.id == id).peekable();
        let mut selected = routed.clone().filter(|row| row["id"] == id).peekable();
        let known = bindings.peek().is_some() || selected.peek().is_some();
        let permitted = bindings.all(|leg| dispatch_transport::reference(&leg.model).is_ok())
            && selected
                .all(|row| crate::dispatch_catalog::admit_row(row, "implement", now).is_ok());
        if known && permitted {
            admitted.push(id.to_owned());
        }
    }
    if explicit.is_empty() && admitted.is_empty() {
        return Err(parameter("no eligible writer probe leg"));
    }
    Ok(admitted)
}

pub(crate) fn probe(state: &Path, args: &Args) -> Result<String, ToolError> {
    crate::leg_ref::check_review_role(args)?;
    let mut argv = vec!["probe".into()];
    strings(args, "leg", "--leg", &mut argv)?;
    let mut bulk = Vec::new();
    boolean(args, "all_writers", "--all-writers", &mut bulk)?;
    boolean(args, "all_reviewers", "--all-reviewers", &mut bulk)?;
    let bundled = bundled_scope();
    if !bundled && bulk.iter().any(|flag| flag == "--all-reviewers") {
        return Err(review_sweep_refused());
    }
    let mut timeout = 30.0;
    if let Some(value) = args.get("timeout") {
        let n = value
            .as_f64()
            .filter(|n| *n > 0.0)
            .ok_or_else(|| parameter("timeout must be a number > 0"))?;
        timeout = (n + 15.0).clamp(30.0, 600.0);
        argv.extend(["--timeout".into(), value.to_string()]);
    }
    let pins: Vec<_> = argv
        .windows(2)
        .filter(|pair| pair[0] == "--leg")
        .map(|pair| pair[1].as_str())
        .collect();
    crate::dispatch_transport::compatibility_pins(state, &pins)?;
    if bundled {
        argv.extend(bulk);
    } else if !bulk.is_empty() {
        for leg in writer_pins(state, &pins)? {
            argv.extend(["--leg".into(), leg]);
        }
    }
    argv.push("--json".into());
    run(state, argv, Duration::from_secs_f64(timeout), true)
}
