//! Revalidate a prepared review when the worker is ready to launch it.

use crate::{
    errors::{RefusalKind, ToolError},
    placement::Args,
};
use pg_worker_core::{
    routing_policy::CandidateSkip,
    run::{
        record::RunRecord,
        supervise::{FinishHook, RunSpec},
    },
};
use serde_json::Value;

pub(crate) fn review_guard(finish: FinishHook, args: &Args, leg: &Value) -> FinishHook {
    let args = args
        .iter()
        .filter(|(key, _)| *key != "prompt")
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let leg = leg.clone();
    finish.with_launch_check(move |record| review_binding(record, &args, &leg))
}

pub(super) fn retry_guard(mut spec: RunSpec, record: &RunRecord, args: &Args) -> RunSpec {
    let leg = record
        .get("attempts")
        .and_then(Value::as_array)
        .and_then(|rows| rows.last())
        .map(|row| &row["leg"])
        .unwrap_or(&Value::Null);
    spec.finish = spec
        .finish
        .take()
        .map(|finish| review_guard(finish, args, leg));
    spec
}

fn review_binding(record: &RunRecord, args: &Args, saved: &Value) -> Option<CandidateSkip> {
    let error = crate::dispatch_catalog::retry_row(super::state_of(record), args, saved).err()?;
    let code = match error {
        ToolError::Refused {
            kind: RefusalKind::LegBinding(code),
            ..
        } => code,
        _ => "stale_binding",
    };
    let reason = if code == "stale_binding" {
        "current review launch binding unavailable".into()
    } else {
        error.into_error_data().message.into_owned()
    };
    Some(CandidateSkip {
        leg: saved["id"].as_str().unwrap_or_default().into(),
        reason,
        code: Some(code),
        evidence: None,
    })
}
