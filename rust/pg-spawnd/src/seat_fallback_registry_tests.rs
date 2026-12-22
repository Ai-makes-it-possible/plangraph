use super::{refused, seat_plans, start_seats};
use pg_worker_core::review_split::REQUIRED_SEATS;
use serde_json::{json, Value};

const MUSE: &str = "opencode-go-muse-ember";
const SUBQ: &str = "opencode-go-subq-savant";
const DEEPSEEK: &str = "opencode-go-deepseek-v4-flash";
const SONNET: &str = "claude-sonnet-5-5-high";

/// The route adapter sends admission results, with unavailable legs already omitted.
fn route(
    legs: impl IntoIterator<Item = (&'static str, &'static str, &'static str, &'static str)>,
) -> Value {
    let legs: Vec<_> = legs
        .into_iter()
        .map(|(id, model, family, harness)| {
            json!({"id": id, "model": model, "family": family, "harness": harness, "tool_mode": "tools"})
        })
        .collect();
    json!({"first_leg": legs[0], "legs": legs})
}

/// Reproduce the admitted route after the first family has become unavailable.
#[test]
fn unavailable_muse_starts_subq_then_deepseek() {
    let route = route([
        (SUBQ, "opencode-go/subq-savant-1.4-free", "subq", "opencode"),
        (
            DEEPSEEK,
            "opencode-go/deepseek-v4.1-flash",
            "deepseek",
            "opencode",
        ),
        (SONNET, SONNET, "claude", "claude"),
    ]);
    let mut families = Vec::new();
    let started = start_seats(&route, REQUIRED_SEATS, |plan| {
        families.push(plan["first_leg"]["family"].clone());
        Ok(json!({"run_id": format!("run-{}", families.len())}))
    })
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert!(started.failure.is_none());
    assert_eq!(started.ids, ["run-1", "run-2"]);
    assert_eq!(families, [json!("subq"), json!("deepseek")]);
}

/// An earlier adapter rank cannot introduce a leg outside the seat chain.
#[test]
fn review_seat_chain_orders_legs_and_excludes_other_families() {
    let excluded = [
        (
            "opencode-meta-muse-ember",
            "meta/muse-ember-1.1",
            "muse",
            "opencode",
        ),
        (
            "opencode-go-kimi-k3",
            "opencode-go/kimi-k3",
            "kimi",
            "opencode",
        ),
        (
            "opencode-go-glm-5.3-flash",
            "opencode-go/glm-5.3-flash",
            "glm",
            "opencode",
        ),
        ("gemini-key", "gemini/gemini-3.8-flash", "google", "gemini"),
    ];
    let chain = [
        (MUSE, "opencode-go/muse-ember-1.1-free", "muse", "opencode"),
        (SUBQ, "opencode-go/subq-savant-1.4-free", "subq", "opencode"),
        (
            DEEPSEEK,
            "opencode-go/deepseek-v4.1-flash",
            "deepseek",
            "opencode",
        ),
        (SONNET, SONNET, "claude", "claude"),
    ];
    let plans = seat_plans(&route(chain), REQUIRED_SEATS)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let rendered: Vec<_> = plans
        .iter()
        .map(|plan| {
            let leg = &plan["first_leg"];
            (&leg["model"], &leg["effort"])
        })
        .collect();
    assert_eq!(
        rendered,
        [
            (&json!("opencode-go/muse-ember-1.1-free"), &json!("max")),
            (&json!("opencode-go/subq-savant-1.4-free"), &json!("max")),
            (&json!("opencode-go/deepseek-v4.1-flash"), &Value::Null),
            (&json!("claude-sonnet-5-5-high"), &json!("high")),
        ]
    );
    for (start, expected) in [[MUSE, SUBQ], [SUBQ, DEEPSEEK], [DEEPSEEK, SONNET]]
        .into_iter()
        .enumerate()
    {
        let route = route(
            excluded
                .into_iter()
                .chain(chain[start..].iter().rev().copied()),
        );
        let mut ids = Vec::new();
        let started = start_seats(&route, REQUIRED_SEATS, |plan| {
            ids.push(plan["first_leg"]["id"].clone());
            Ok(json!({"run_id": format!("run-{}", ids.len())}))
        })
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert!(started.failure.is_none());
        assert_eq!(ids, expected.map(Value::from));
    }
}

/// A launch-time rate limit still lets the next two families start.
#[test]
fn rate_limited_muse_launch_advances_to_subq_and_deepseek() {
    assert_muse_launch_refusal_advances("seat_leg_limited: quota");
}

/// An admitted leg can be refused by the launch host after routing.
#[test]
fn host_refused_muse_launch_advances_to_subq_and_deepseek() {
    assert_muse_launch_refusal_advances("unavailable: not_served_on_host");
}

/// Both refusal kinds preserve the skipped leg and its reason in later plans.
fn assert_muse_launch_refusal_advances(reason: &str) {
    let route = route([
        (MUSE, "opencode-go/muse-ember-1.1-free", "muse", "opencode"),
        (SUBQ, "opencode-go/subq-savant-1.4-free", "subq", "opencode"),
        (
            DEEPSEEK,
            "opencode-go/deepseek-v4.1-flash",
            "deepseek",
            "opencode",
        ),
    ]);
    let mut seen = Vec::new();
    let result = start_seats(&route, REQUIRED_SEATS, |plan| {
        let leg = plan["first_leg"]["id"].as_str().unwrap();
        seen.push(leg.to_owned());
        if leg == MUSE {
            Err(refused(reason.into()))
        } else {
            assert_eq!(plan["skipped"][0]["leg"], MUSE);
            assert_eq!(plan["skipped"][0]["reason"], reason);
            Ok(json!({"run_id": format!("run-{}", seen.len())}))
        }
    })
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(seen, [MUSE, SUBQ, DEEPSEEK]);
    assert_eq!(result.ids, ["run-2", "run-3"]);
    assert!(result.failure.is_none());
}
