//! A writer order with Sonnet as second writer, built from fixtures: Sol first, Sonnet while the
//! Claude week is below 45 percent used, as the shipped policy orders them.
use super::*;

const SONNET: &str = "claude-sonnet-5-6";
const GPT_RESET: i64 = TICK + 500_000;
const CLAUDE_RESET: i64 = TICK + 300_000;
const FIVE_HOUR_RESET: i64 = TICK + 9_000;

fn codex(remaining: i64) -> Value {
    json!({"provider":"codex","window_key":"weekly","remaining_percentage":remaining,
        "created_at":TICK,"next_reset_at":GPT_RESET})
}

fn claude(remaining: i64, created_at: i64) -> Value {
    json!({"provider":"claude","window_key":"weekly","remaining_percentage":remaining,
        "created_at":created_at,"next_reset_at":CLAUDE_RESET})
}

fn five_hour(remaining: i64) -> Value {
    json!({"provider":"claude","window_key":"5h","remaining_percentage":remaining,
        "created_at":TICK,"next_reset_at":FIVE_HOUR_RESET})
}

/// The deployed policy, the Sonnet route and an independent reviewer.
fn shipped() -> Live {
    shipped_with(true)
}

/// The deployed policy, with the Sonnet block of its writer order kept or dropped.
fn shipped_with(sonnet: bool) -> Live {
    let text = include_str!("../../../../../../../deploy/feeder/policy.toml");
    let mut table: toml::Table = text.parse().unwrap();
    if !sonnet {
        table["writer_models"].as_array_mut().unwrap().truncate(1);
    }
    // Keep this fixture focused on the deployed model order and quota floors.
    table.remove("landing_backlog_max");
    table.remove("open_pr_bound");
    table["max_writers"]
        .as_table_mut()
        .unwrap()
        .insert("tower-1".into(), 1.into());
    let mut live = Live::new("tower-1", "");
    fs::write(&live.options.policy, toml::to_string(&table).unwrap()).unwrap();
    live.options.writer_route = |_, _, _, _, excluded| {
        Some(json!({"legs": match excluded {
            None => json!([{"model":SONNET,"id":"sonnet-leg","family":"anthropic","harness":"claude"}]),
            Some(_) => json!([{"family":"independent"}]),
        }}))
    };
    live.options.open_pulls = |_, _| Ok(0);
    live.options.landing_backlog = |_, _, _| Default::default();
    live
}

/// A Sol-only order at its ceiling still names the reset of its window.
#[test]
fn sol_alone_at_its_ceiling_names_its_reset() {
    let mut live = shipped_with(false);
    live.options.local_quota = |_, _| Ok(json!([codex(10)]));
    let row = live.decide();
    assert_eq!(row["reason"], "provider_quota", "{row}");
    assert_eq!(
        row["limits"]["provider_limit_until"].as_f64(),
        Some(GPT_RESET as f64),
        "{row}"
    );
}

#[test]
fn the_shipped_policy_names_sol_then_sonnet() {
    let text = include_str!("../../../../../../../deploy/feeder/policy.toml");
    let policy = crate::feeder::policy::Policy::parse(text).unwrap();
    let models: Vec<_> = policy
        .writer_models
        .iter()
        .map(|m| m.model.as_str())
        .collect();
    assert_eq!(models, ["gpt-6.2-sol", SONNET]);
    assert_eq!(policy.writer_models[1].weekly_floor_percent, Some(55.0));
}

#[test]
fn sol_goes_first_while_it_has_headroom() {
    let mut live = shipped();
    live.options.local_quota = |_, _| Ok(json!([codex(50), claude(90, TICK)]));
    let row = live.decide();
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert_eq!(
        row["writer_selection"]["chosen_model"], "gpt-6.2-sol",
        "{row}"
    );
}

#[test]
fn sonnet_writes_at_sols_floor_while_the_claude_week_is_below_45_percent_used() {
    let mut live = shipped();
    live.options.local_quota = |_, _| Ok(json!([codex(10), claude(56, TICK)]));
    let row = live.decide();
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert_eq!(row["writer_selection"]["chosen_model"], SONNET, "{row}");
    assert_eq!(
        row["writer_selection"]["skipped"],
        json!([{"model":"gpt-6.2-sol","reason":"ceiling"}])
    );
}

#[test]
fn both_at_their_floors_stop_with_the_real_reset_time() {
    let mut live = shipped();
    // 45 percent used is not below 45 percent.
    live.options.local_quota = |_, _| Ok(json!([codex(10), claude(55, TICK)]));
    let row = live.decide();
    assert_eq!(row["reason"], "provider_quota", "{row}");
    assert!(row["would_start"].is_null(), "{row}");
    assert_eq!(
        row["limits"]["provider_limit_until"].as_f64(),
        Some(CLAUDE_RESET as f64),
        "{row}"
    );
}

#[test]
fn a_busy_five_hour_window_does_not_stop_sonnet_in_an_allowed_week() {
    let mut live = shipped();
    // 5 hours: 60 percent used; week: 20 percent used.
    live.options.local_quota = |_, _| Ok(json!([codex(10), five_hour(40), claude(80, TICK)]));
    let row = live.decide();
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert_eq!(row["writer_selection"]["chosen_model"], SONNET, "{row}");
}

#[test]
fn a_week_used_beyond_45_percent_stops_sonnet_with_the_week_reset() {
    let mut live = shipped();
    live.options.local_quota = |_, _| Ok(json!([codex(10), five_hour(90), claude(54, TICK)]));
    let row = live.decide();
    assert_eq!(row["reason"], "provider_quota", "{row}");
    assert!(row["would_start"].is_null(), "{row}");
    assert_eq!(
        row["limits"]["provider_limit_until"].as_f64(),
        Some(CLAUDE_RESET as f64),
        "{row}"
    );
}

#[test]
fn an_exhausted_five_hour_window_stops_sonnet_until_its_reset() {
    let mut live = shipped();
    live.options.local_quota = |_, _| Ok(json!([codex(10), five_hour(5), claude(80, TICK)]));
    let row = live.decide();
    assert_eq!(row["reason"], "provider_quota", "{row}");
    assert!(row["would_start"].is_null(), "{row}");
    assert_eq!(
        row["limits"]["provider_limit_until"].as_f64(),
        Some(FIVE_HOUR_RESET as f64),
        "{row}"
    );
}

#[test]
fn a_missing_or_old_claude_week_closes_the_pick_and_names_no_reset() {
    let mut live = shipped();
    live.options.local_quota = |_, _| Ok(json!([codex(10)]));
    let row = live.decide();
    assert_eq!(row["reason"], "provider_quota", "{row}");
    assert_eq!(
        row["writer_selection"]["skipped"][1],
        json!({"model":SONNET,"reason":"unknown"})
    );
    assert!(row["limits"]["provider_limit_until"].is_null(), "{row}");
    live.options.local_quota = |_, _| Ok(json!([codex(10), claude(90, TICK - 10_000_000)]));
    let row = live.decide();
    assert_eq!(row["reason"], "provider_quota", "{row}");
    assert_eq!(
        row["writer_selection"]["skipped"][1],
        json!({"model":SONNET,"reason":"stale"})
    );
    assert!(row["limits"]["provider_limit_until"].is_null(), "{row}");
}
