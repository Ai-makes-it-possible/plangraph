//! A running Keeper that lacks a route of main: its program is older than the code that calls it.
use super::{repo::checkout, Context, Observation, Severity, Signal};
use crate::keeper_deploy::route_parity;
use serde_json::{json, Value};
use std::time::Duration;

pub(super) const ID: &str = "keeper.routes";

/// Compare the running Keeper with main of the remote. Anything unread leaves the check blind.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let repo = checkout(ctx).display().to_string();
    let git = |args: &[&str]| -> Result<String, String> {
        let args = [&["-C", repo.as_str()], args].concat();
        let output = ctx
            .probe
            .run_within("git", &args, Duration::from_secs(30))?;
        if output.code != Some(0) {
            return Err(format!("git {} failed", args[2..].join(" ")));
        }
        Ok(output.stdout)
    };
    let listing = git(&["ls-remote", "--exit-code", "origin", "refs/heads/main"])?;
    let head = listing
        .split_whitespace()
        .next()
        .filter(|head| head.len() == 40 && head.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("main of the remote has no commit id")?;
    let mut sources: [String; 4] = Default::default();
    for (source, path) in sources.iter_mut().zip(route_parity::SOURCES) {
        // Without a fetch: a commit the checkout does not hold yet keeps the check blind.
        *source = git(&["show", &format!("{head}:{path}")])?;
    }
    let routes = route_parity::parse(&sources)?;
    let missing = route_parity::missing(&routes, &mut |method, path| {
        ctx.probe.http_status(method, path)
    })?;
    let signals = (!missing.is_empty()).then(|| {
        let summary = format!(
            "the running keeper lacks {} route(s) of main: {}",
            missing.len(),
            missing
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        );
        let mut signal = Signal::new("missing", Severity::Urgent, &summary);
        signal.evidence = json!({"missing": missing, "main": head});
        signal
    });
    Ok(Observation {
        blind: None,
        complete: true,
        signals: signals.into_iter().collect(),
        data: Value::Null,
    })
}

#[cfg(test)]
#[path = "keeper_routes_tests.rs"]
mod tests;
