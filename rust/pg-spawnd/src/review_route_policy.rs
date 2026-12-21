//! Guard the ordinary preference before selecting or admitting a review.
use crate::placement::Args;
use serde_json::Value;

/// Keep the planner's protected routes out of ordinary catalog ranking.
pub(crate) fn guarded_review(args: &Args) -> bool {
    args.get("card")
        .is_some_and(|card| card["required_review_pair"] == true)
        || guarded_single_review(args)
}

/// Native paired admission carries its own seat policy alongside the card guards.
pub(crate) fn guarded_single_review(args: &Args) -> bool {
    const LARGEST_REVIEW_WINDOW: u64 = 1_048_576;
    let card = args.get("card").unwrap_or(&Value::Null);
    args.get("seats") == Some(&Value::Bool(true))
        || ["review_parts", "witness_required", "privacy_sensitive"]
            .iter()
            .any(|flag| card[*flag] == true)
        || card["privacy"] == "sensitive"
        || card["effort_decision"] == "D-6804"
        || card["review_document"] == "train_delta"
        || matches!(card["risk"].as_str(), Some("high" | "critical"))
        || card["risk_tags"]
            .as_array()
            .is_some_and(|tags| !tags.is_empty())
        || card["estimate_tokens"]
            .as_u64()
            .is_some_and(|estimate| estimate > LARGEST_REVIEW_WINDOW)
        || [
            card.get("paths").unwrap_or(&card["write_set"]),
            &card["diff_ref"]["paths"],
        ]
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(Value::as_str)
        .any(sensitive_path)
}

/// Recognize the planner's auth and secrets path tokens.
pub(crate) fn sensitive_path(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let stem = path
        .rsplit_once('.')
        .filter(|(_, ext)| !ext.contains(['/', '\\']))
        .map_or(path.as_str(), |(stem, _)| stem);
    stem.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| {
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
        })
}

/// Keep potentially witnessed legs in their planner positions before launch binds the provider.
pub(crate) fn witnessed_leg(leg: &Value) -> bool {
    leg["model"]
        .as_str()
        .and_then(|model| model.split_once('/'))
        .is_some_and(|(provider, _)| matches!(provider, "omniroute" | "mimo"))
}

/// Route admission must also respect the existing ordering around witnessed candidates.
pub(crate) fn preserve_order(args: &Args, plan: &Value) -> bool {
    guarded_review(args)
        || plan["review_order_protected"] == true
        || plan["legs"]
            .as_array()
            .is_some_and(|legs| legs.iter().any(witnessed_leg))
}
