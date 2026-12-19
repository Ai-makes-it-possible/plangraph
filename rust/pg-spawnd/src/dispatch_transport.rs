//! Run the planner's permanent transport check on request and launch facts.

use crate::{
    errors::{RefusalKind, ToolError},
    launch::LaunchSpec,
    leg_ref::{AdapterCatalog, LegCatalog},
    placement::Args,
};
use pg_worker_core::routing_policy::{
    checked_launch_program, CandidateSkip, LegTransportFacts, GATEWAY_TRANSPORT_DISABLED,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    ffi::OsStr,
    io::{Read, Write},
    path::{Path, PathBuf},
};

/// Preserve the diagnostic and stable reason on the existing spawn refusal surface.
pub(crate) fn refusal(skip: CandidateSkip) -> ToolError {
    let code = skip.code.unwrap_or("leg_disabled");
    ToolError::Refused {
        kind: RefusalKind::LegBinding(code),
        message: format!("{code}: {}", skip.reason),
        legs: vec![],
    }
}

/// Check qualified models and legacy IDs whose bindings predate the installed catalog.
pub(crate) fn reference(selector: &str) -> Result<(), ToolError> {
    let model = match selector {
        "opencode-meta-muse-ember" => "meta/muse-ember-1.1",
        "opencode-console-muse-spark" => "console-meta/muse-spark-1.3-contributor",
        model => model,
    };
    check(LegTransportFacts::new(selector, "", "", None, model, &[]))
}

/// Refuse a definitively disabled raw selector before routing or catalog reads.
pub(crate) fn selection(args: &Args) -> Result<(), ToolError> {
    let harness = args.get("harness").and_then(Value::as_str).unwrap_or("");
    check(LegTransportFacts::new("", harness, "", None, "", &[]))?;
    for selector in ["leg", "model"]
        .into_iter()
        .filter_map(|key| args.get(key).and_then(Value::as_str))
    {
        reference(selector)?;
    }
    Ok(())
}

/// Resolve named pins before passing a request to a compatibility launch or probe.
pub(crate) fn compatibility_pins(state: &Path, selectors: &[&str]) -> Result<(), ToolError> {
    for selector in selectors {
        reference(selector)?;
    }
    if selectors.iter().any(|selector| !selector.contains('/')) {
        for row in AdapterCatalog::new(state).legs()? {
            if selectors.contains(&row.id.as_str()) || selectors.contains(&row.model.as_str()) {
                reference(&row.model)?;
            }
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
    let path = spec.env.iter().find_map(|(key, value)| {
        (key == "PATH" || cfg!(windows) && key.eq_ignore_ascii_case("PATH"))
            .then(|| OsStr::new(value))
    });
    checked(program, &spec.cwd, path, &spec.argv[1..]).map(|_| ())
}

/// Check the target and model flags together, returning the resolved file to the launcher.
fn checked(
    program: &str,
    cwd: &Path,
    path: Option<&OsStr>,
    args: &[String],
) -> Result<Option<PathBuf>, ToolError> {
    let resolved = checked_launch_program(OsStr::new(program), cwd, path).map_err(refusal)?;
    let mut flags = args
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
    Ok(resolved)
}

#[derive(Deserialize)]
struct CheckoutLaunch {
    program: String,
    cwd: PathBuf,
    path: Option<String>,
    model: Option<String>,
    args: Vec<String>,
    prior_refusal: Option<String>,
}

/// Apply the same executable and model policy to the checkout runner's final prepared command.
pub(crate) fn checkout(input: impl Read, out: &mut dyn Write) -> Result<(), String> {
    let request: CheckoutLaunch =
        serde_json::from_reader(input).map_err(|error| error.to_string())?;
    let result = if let Some(prior) = request.prior_refusal {
        json!([request.program, prior, null])
    } else {
        let model = request.model.as_deref().map_or(Ok(()), reference);
        match model.and_then(|()| {
            checked(
                &request.program,
                &request.cwd,
                request.path.as_deref().map(OsStr::new),
                &request.args,
            )
        }) {
            Ok(path) => json!([
                path.unwrap_or_else(|| PathBuf::from(request.program)),
                null,
                null
            ]),
            Err(error) => json!([
                request.program, error.into_error_data().message,
                {"code": GATEWAY_TRANSPORT_DISABLED}
            ]),
        }
    };
    writeln!(out, "{result}").map_err(|error| error.to_string())
}

/// Translate the planner's typed refusal without repeating the transport rules.
fn check(facts: LegTransportFacts) -> Result<(), ToolError> {
    facts
        .permanent_skip()
        .map_or(Ok(()), |skip| Err(refusal(skip)))
}
