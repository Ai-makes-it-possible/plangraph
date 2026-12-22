use super::*;

const AGY: &str = "agy-gemini-4-hydrogen-high";
const MUSE: &str = "opencode-go-muse-ember";
const SUBQ: &str = "opencode-go-subq-savant";

/// Provider prefixes must never reintroduce a shared cap for unrelated free models.
#[test]
fn registry_only_declares_plan_and_model_seat_limits() {
    let catalog: Value =
        serde_json::from_str(include_str!("../../../catalog/ai-registry.json")).unwrap();
    assert!(catalog["policy"].get("free_concurrency").is_none());
}

/// Go subscription seats share a cap while AGY keeps its own capacity.
#[test]
fn six_catalog_reviews_share_paid_opencode_go_and_agy() {
    let state = tempfile::tempdir().unwrap();
    let muse = json!({"id": MUSE, "model": "opencode-go/muse-ember-1.1-free",
                      "harness":"opencode", "tier":"subscription", "family":"muse"});
    let subq = json!({"id": SUBQ, "model": "opencode-go/subq-savant-1.4-free",
                      "harness":"opencode", "tier":"subscription", "family":"subq"});
    let hydrogen = json!({"id": AGY, "model":"gemini-4-hydrogen-high",
                          "harness":"agy", "tier":"subscription", "family":"gemini"});
    let held: Vec<_> = [&muse, &subq, &muse, &subq, &hydrogen, &hydrogen]
        .into_iter()
        .map(|leg| {
            reserve_now(state.path(), leg, &Value::Null)
                .unwrap_or_else(|error| panic!("{}", error.into_error_data().message))
                .expect("the selected leg has capacity")
        })
        .collect();
    let error = reserve_now(state.path(), &muse, &Value::Null)
        .err()
        .expect("both Go models share the same full bucket");
    assert_eq!(
        error.into_error_data().message,
        format!("seat_queue_timeout: {MUSE} runs 4 of 4 seats after 0s; use the fallback seats")
    );
    assert_eq!(held.len(), 6);
}

struct Rerouted(f64, Value);

impl Ports for Rerouted {
    fn route(&mut self) -> Result<Value, ToolError> {
        Ok(self.1.clone())
    }

    fn now(&self) -> f64 {
        self.0
    }

    fn sleep(&mut self, duration: Duration) {
        self.0 += duration.as_secs_f64();
    }
}

/// Wait for a new route before admitting its first leg, even if that leg already has capacity.
#[test]
fn native_capacity_uses_the_fresh_route_after_a_poll() {
    let state = tempfile::tempdir().unwrap();
    let muse =
        json!({"id":MUSE,"model":"opencode-go/muse","harness":"opencode","tier":"subscription"});
    let hydrogen =
        json!({"id":AGY,"model":"gemini-4-hydrogen-high","harness":"agy","tier":"subscription"});
    let policy = json!({"legs":{(MUSE):1},"queue_wait_seconds":60,"poll_seconds":1});
    let _full = reserve_now(state.path(), &muse, &policy)
        .ok()
        .flatten()
        .unwrap();
    let available = reserve_now(state.path(), &hydrogen, &policy)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert!(
        available.is_some(),
        "the later leg has capacity before the poll"
    );
    drop(available);
    let initial = json!({"first_leg":muse,"legs":[muse,hydrogen],"seat_admission":policy});
    let fresh = json!({"first_leg":hydrogen,"legs":[hydrogen,muse],"seat_admission":policy});
    let mut ports = Rerouted(1000.0, fresh.clone());
    let (admitted, slot) = admit(state.path(), initial, &mut ports)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(admitted, fresh);
    assert!(slot.is_some());
    assert_eq!(ports.now(), 1001.0);
}

/// Free seats for different models can run together, including aliases of a capped model.
#[test]
fn keyless_opencode_caps_each_model_and_shares_its_aliases() {
    let state = tempfile::tempdir().unwrap();
    let one = |id, model| {
        json!({
            "id": id, "model": model, "harness": "opencode", "tier": "free"
        })
    };
    let deepseek = one("deepseek-free", "opencode/deepseek-v4.1-flash-free");
    let alias = one("deepseek-alias", "opencode/deepseek-v4.1-flash-free");
    let another = one("other-free", "opencode/other-free");
    let held = reserve_now(state.path(), &deepseek, &Value::Null)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert!(held.is_some());
    let result = reserve_now(state.path(), &alias, &Value::Null);
    assert!(result.is_err_and(|err| is_queue_refusal(&err)));
    let other = reserve_now(state.path(), &another, &Value::Null)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert!(other.is_some());
}

/// Route evidence aggregates active reviews across the provider's models and plans.
#[test]
fn route_reports_live_seats_by_provider() {
    let active = |model, tier| {
        json!({
            "role": "review", "status": "running",
            "plan": {"first_leg": {"id": model, "model": model, "tier": tier, "harness": "opencode"}}
        })
    };
    let first = active("opencode-go/muse-ember-1.1-free", "subscription");
    let second = active("opencode-go/deepseek-v4.1-flash", "subscription");
    let mut preview = active("opencode-go/beam-free", "free");
    preview["dry_run"] = json!(true);
    let mut plan = json!({});
    report_usage(&mut plan, &[first, second, preview]);
    assert_eq!(
        plan["seat_admission"]["in_use_by_provider"],
        json!({"opencode-go": 2})
    );
}

/// A queued seat rejects a different leg on the same harness even across providers.
#[test]
fn a_queued_review_refuses_another_provider_on_the_same_harness() {
    let state = tempfile::tempdir().unwrap();
    let original = json!({
        "id":"deepseek-free", "model":"opencode/deepseek-v4.1-flash-free",
        "harness":"opencode", "tier":"free"
    });
    let alternative = json!({
        "id":"muse", "model":"opencode-go/muse-ember-1.1-free",
        "harness":"opencode", "tier":"subscription"
    });
    let plan = |leg: &Value| {
        json!({
            "first_leg":leg, "legs":[leg],
            "seat_admission":{"queue_wait_seconds":60, "poll_seconds":1}
        })
    };
    let mut ports = Rerouted(1000.0, plan(&alternative));
    let _occupied = admit(state.path(), plan(&original), &mut ports)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message))
        .1
        .expect("free leg holds a reservation");
    let error = admit(state.path(), plan(&original), &mut ports)
        .err()
        .expect("the queued harness may not change legs");
    assert_eq!(error.into_error_data().message,
        "seat_leg_limited: deepseek-free left the route while the seat queued and muse is the same harness; use the fallback seats");
    assert_eq!(ports.now(), 1001.0);
}

/// A saturated smart seat uses the weak pair even when another bucket has room.
#[test]
fn saturated_smart_leg_uses_the_weak_pair() {
    let state = tempfile::tempdir().unwrap();
    let primary =
        json!({"id":MUSE,"model":"opencode-go/muse","harness":"opencode","tier":"subscription"});
    let alternative =
        json!({"id":AGY,"model":"gemini-4-hydrogen-high","harness":"agy","tier":"subscription"});
    let held = reserve_now(state.path(), &primary, &json!({"legs":{(MUSE):1}}))
        .ok()
        .flatten()
        .unwrap();
    let plan = json!({
        "first_leg":primary, "legs":[primary,alternative],
        "reasons":["smart_review_muse_seat"], "smart_review_candidates":[AGY],
        "seat_admission":{"legs":{(MUSE):1},"queue_wait_seconds":0.05}
    });
    assert!(matches!(
        admit_review_route(state.path(), &crate::placement::Args::default(), plan),
        Ok(ReviewRoute::WeakPair)
    ));
    drop(held);
}
