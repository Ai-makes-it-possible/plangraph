//! Run the planner's permanent transport check on request and launch facts.

use crate::{
    errors::{RefusalKind, ToolError},
    launch::LaunchSpec,
    placement::Args,
};
use pg_worker_core::routing_policy::{executable_transport_skip, CandidateSkip, LegTransportFacts};
use serde_json::Value;
use std::ffi::OsStr;

/// Preserve the diagnostic and stable reason on the existing spawn refusal surface.
pub(crate) fn refusal(skip: CandidateSkip) -> ToolError {
    let code = skip.code.unwrap_or("leg_disabled");
    ToolError::Refused {
        kind: RefusalKind::LegBinding(code),
        message: format!("{code}: {}", skip.reason),
        legs: vec![],
    }
}

/// Check a qualified model selector independently of any caller-provided harness.
pub(crate) fn reference(model: &str) -> Result<(), ToolError> {
    check(LegTransportFacts::new("", "", "", None, model, &[]))
}

/// Refuse a definitively disabled raw selector before routing or catalog reads.
pub(crate) fn selection(args: &Args) -> Result<(), ToolError> {
    let harness = args.get("harness").and_then(Value::as_str).unwrap_or("");
    check(LegTransportFacts::new("", harness, "", None, "", &[]))?;
    for key in ["leg", "model"] {
        if let Some(model) = args.get(key).and_then(Value::as_str) {
            reference(model)?;
        }
    }
    Ok(())
}

/// Check the selected row before it can be used to prepare an attempt.
pub(crate) fn leg(row: &Value) -> Result<(), ToolError> {
    let harness = row["harness"].as_str().unwrap_or("");
    let model = row["model"].as_str().unwrap_or("");
    check(LegTransportFacts::new("", harness, "", None, model, &[]))
}

/// Recheck the target returned by the renderer after any model or executable substitution.
pub(crate) fn rendered(spec: &LaunchSpec) -> Result<(), ToolError> {
    let Some(program) = spec.argv.first() else {
        return Ok(());
    };
    let parent_path = std::env::var_os("PATH");
    let path = spec
        .env
        .get("PATH")
        .map(OsStr::new)
        .or(parent_path.as_deref());
    if let Some(skip) = executable_transport_skip(OsStr::new(program), &spec.cwd, path) {
        return Err(refusal(skip));
    }
    let mut flags = spec.argv[1..]
        .iter()
        .map(String::as_str)
        .take_while(|arg| *arg != "--");
    while let Some(flag) = flags.next() {
        let model = match flag {
            "--model" | "-m" => flags.next(),
            _ => flag.strip_prefix("--model="),
        };
        if let Some(model) = model {
            reference(model)?;
        }
    }
    Ok(())
}

/// Translate the planner's typed refusal without repeating the transport rules.
fn check(facts: LegTransportFacts) -> Result<(), ToolError> {
    facts
        .permanent_skip()
        .map_or(Ok(()), |skip| Err(refusal(skip)))
}
