//! The base and effort policy at native launch.
use super::super::{model_args, writer_effort, WRITER_EFFORT, WRITER_MODEL};
use super::writer_base;
use serde_json::json;

/// Both launch and batch repair use main when no base was pinned.
#[test]
fn writer_launch_policy_empty_base_uses_main() {
    for card in [json!({}), json!({"base_reason":"explicit repair"})] {
        assert_eq!(
            writer_base(&json!({"base_ref": ""}), &card).unwrap(),
            "refs/heads/main",
        );
    }
    let rewritten =
        json!({"base_ref":"refs/heads/plangraph-placement/00000000000000000000000000000000"});
    assert_eq!(
        writer_base(&rewritten, &json!({"lane_admitted":true})).unwrap(),
        "refs/heads/main"
    );
}

/// A routine main launch is allowed and an alternate base still needs a reason.
#[test]
fn writer_launch_policy_main_needs_no_reason() {
    assert_eq!(
        writer_base(&json!({}), &json!({})).unwrap(),
        "refs/heads/main"
    );
    let main = json!({"base_ref": "refs/heads/main"});
    assert_eq!(writer_base(&main, &json!({})).unwrap(), "refs/heads/main");
    let alternate = json!({"base_ref": "refs/heads/alternate"});
    assert!(writer_base(&alternate, &json!({}))
        .unwrap_err()
        .contains("requires base_reason"));
    assert_eq!(
        writer_base(&alternate, &json!({"base_reason":"approved repair"})).unwrap(),
        "refs/heads/alternate"
    );
}

/// Medium and high are standard, while elevated effort keeps the D-id check.
#[test]
fn writer_launch_policy_only_xhigh_requires_decision() {
    assert_eq!(WRITER_MODEL, "gpt-6.2-sol");
    assert_eq!(writer_effort(&json!({"effort":"high"})).unwrap(), "high");
    assert_eq!(
        writer_effort(&json!({"effort":"medium"})).unwrap(),
        "medium"
    );
    assert_eq!(
        writer_effort(&json!({"effort":"xhigh","effort_decision":"D-6397"})).unwrap(),
        "xhigh"
    );
    for card in [
        json!({"effort":"xhigh"}),
        json!({"effort":"xhigh","effort_decision":"because"}),
        json!({"effort":"xhigh","effort_decision":"D-"}),
    ] {
        assert!(writer_effort(&card)
            .unwrap_err()
            .starts_with("effort_needs_decision"));
    }
    assert!(writer_effort(&json!({"effort":"low"}))
        .unwrap_err()
        .starts_with("effort_invalid"));
    assert_eq!(model_args("high")[3], "model_reasoning_effort=high");
    assert_eq!(model_args(WRITER_EFFORT)[5], "model_context_window=1000000");
}
