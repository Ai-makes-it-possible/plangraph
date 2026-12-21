//! Precedence constraints shared by native review selection and fallback.
use crate::{
    errors::ToolError,
    placement::{parameter, Args},
};
use pg_worker_core::writer_families::{keeper_family_table, python_command};
use serde_json::Value;

pub(crate) const PROTECTED: &str = "review_order_protected";
const LARGE_CONTEXT: u64 = 1_048_576;

/// Preserve admitted order when the planner disables smart review or assigns dedicated seats.
pub(crate) fn guarded(args: &Args, plan: &Value) -> bool {
    let card = args.get("card").unwrap_or(&Value::Null);
    let writers = args.get("writer_families").and_then(Value::as_array);
    plan[PROTECTED] == true
        || card["witness_required"] == true
        || card["effort_decision"] == "D-6804"
        || card["required_review_pair"] == true
        || card["review_parts"] == true
        || card["privacy"] == "sensitive"
        || card["privacy_sensitive"] == true
        || card["estimate_tokens"]
            .as_u64()
            .is_some_and(|size| size > LARGE_CONTEXT)
        || sensitive(card, &[])
        || writers.is_some_and(|names| {
            names.contains(&Value::from("openai")) && !names.contains(&Value::from("anthropic"))
        })
}

/// Normalize resolved writer sources through the same family table used by Keeper.
pub(crate) fn canonical_writers(values: &Value) -> Result<Vec<String>, ToolError> {
    let names: Vec<_> = values
        .as_array()
        .into_iter()
        .flatten()
        .filter(|name| !name.is_null())
        .map(|name| {
            name.as_str()
                .map(str::trim)
                .ok_or_else(|| parameter("invalid writer family"))
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    if names.is_empty() {
        return Ok(names);
    }
    let table = keeper_family_table(&names, &|| python_command(None)).map_err(parameter)?;
    names
        .iter()
        .map(|name| {
            table
                .canonical
                .get(name)
                .filter(|family| table.registered.contains(*family))
                .cloned()
                .ok_or_else(|| parameter("unresolved writer family"))
        })
        .collect()
}

/// Recognize the planner's two sensitive risk tags, including advisory path tokens.
pub(crate) fn sensitive(card: &Value, changed: &[String]) -> bool {
    card["risk_tags"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|tag| tag == "auth" || tag == "secrets")
        || card
            .get("paths")
            .unwrap_or(&card["write_set"])
            .as_array()
            .into_iter()
            .flatten()
            .chain(card["diff_ref"]["paths"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .chain(changed.iter().map(String::as_str))
            .any(sensitive_path)
}

/// Match the auth and secrets token rules of planner path risk inference.
fn sensitive_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/").to_ascii_lowercase();
    let (dirs, file) = normalized.rsplit_once('/').unwrap_or(("", &normalized));
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let sensitive = |token| {
        matches!(
            token,
            "auth"
                | "security"
                | "crypto"
                | "secret"
                | "secrets"
                | "token"
                | "tokens"
                | "credential"
                | "credentials"
        )
    };
    dirs.split('/')
        .chain([stem])
        .flat_map(|part| part.split(|c: char| !c.is_ascii_alphanumeric()))
        .any(sensitive)
        || sensitive(file)
}

/// Identify an admitted gateway witness candidate without accepting a CLI model report as proof.
pub(crate) fn witness_boundary(leg: &Value) -> bool {
    leg["model"]
        .as_str()
        .and_then(|model| model.split_once('/'))
        .is_some_and(|(provider, _)| matches!(provider, "omniroute" | "mimo"))
}

/// Preserve each gateway seat's position while reordering the runs of CLI seats between them.
pub(crate) fn order_between_witnesses<K: Ord>(legs: &mut [Value], rank: impl Fn(&Value) -> K) {
    for segment in legs.split_mut(witness_boundary) {
        segment.sort_by_key(&rank);
    }
}

/// Read the persisted protected-order decision in downstream admission and health paths.
pub(crate) fn preserve_order(plan: &Value) -> bool {
    plan[PROTECTED] == true
}
