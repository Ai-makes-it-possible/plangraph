use super::*;

/// The seat adapter keeps dispatch refusals and bypasses only general cached readiness.
#[test]
fn adapter_refusal_precedence() {
    let request: Request = serde_json::from_value(json!([
        "implement", "origin", "local readiness stale",
        ["disk refused", 6000, {}, false,
            {"remote": {"dispatch_refusal": "target refused"}},
            {"remote": "earlier lane refusal"}, "selected-leg"],
        null, false, {}, true, [1024, 1024]
    ]))
    .unwrap();
    assert_eq!(local_refusal(&request), Some("disk refused"));
    assert_eq!(
        request.remotes.refusals()["remote"].as_deref(),
        Some("target refused")
    );
    let row = json!({
        "served_legs_checked_at": 10.0,
        "served_legs": {"selected-leg": {"served": false, "reason": "model unavailable"}}
    });
    assert_eq!(
        unserved_leg(&row, "selected-leg", 20.0).as_deref(),
        Some("leg_not_served: selected-leg (model unavailable)")
    );
    assert_eq!(unserved_leg(&row, "selected-leg", 3610.0), None);
}
