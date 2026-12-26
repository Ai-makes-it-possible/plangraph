//! A source the tick only notices as missing is still a shadow coverage gap.
use super::*;
use crate::feeder::shadow::{record, Outcome, Shadow};

/// Record one decision as the scheduled shadow does and read it back.
fn recorded(live: &Live, row: &Value) -> Shadow {
    let path = live.dir.path().join("shadow.json");
    let _ = fs::remove_file(&path);
    record(&path, TICK, row).unwrap();
    serde_json::from_slice::<Vec<Shadow>>(&fs::read(path).unwrap())
        .unwrap()
        .remove(0)
}

/// The feeder still proposes work, and the record does not count it as evaluated.
fn assert_gap(live: &Live, kind: &str) {
    let row = live.decide();
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert_eq!(row["notice_kinds"], json!([kind]), "{row}");
    let sample = recorded(live, &row);
    assert_eq!(sample.outcome, Outcome::Unavailable, "{row}");
    assert_eq!(sample.reason_code, "source_unavailable");
    assert_eq!(sample.batches.len(), 1, "{row}");
}

#[test]
fn a_tick_with_stale_quota_is_source_unavailable_and_still_decides() {
    let mut live = Live::new("fixture-worker", "[max_writers]\nfixture-worker = 5\n");
    live.options.local_quota = |_, _| Ok(json!([]));
    assert_gap(&live, "quota_stale");
}

#[test]
fn a_tick_with_a_failed_windows_ram_probe_is_source_unavailable_and_still_decides() {
    let mut live = Live::new("fixture-worker", "[max_writers]\nfixture-worker = 5\n");
    live.env.insert("WSL_INTEROP".into(), "fixture".into());
    assert_gap(&live, "windows_ram_live_probe");
}

#[test]
fn a_tick_with_an_unreadable_booking_store_is_source_unavailable_and_still_decides() {
    let live = Live::new("fixture-worker", "[max_writers]\nfixture-worker = 5\n");
    fs::create_dir_all(
        live.dir
            .path()
            .join(".local/state/plangraph/leg-state.sqlite"),
    )
    .unwrap();
    assert_gap(&live, "quota_booking_unreadable");
}

/// Only the typed kind marks a gap; neither a healthy tick nor message text does.
#[test]
fn a_notice_that_is_no_source_gap_stays_evaluated() {
    let live = Live::new("fixture-worker", "[max_writers]\nfixture-worker = 5\n");
    let mut row = live.decide();
    assert_eq!(row["notice_kinds"], json!([]), "{row}");
    assert_eq!(recorded(&live, &row).outcome, Outcome::Proposed);
    row["notice_kinds"] = json!(["informational"]);
    row["notices"] = json!(["quota_stale: the text alone is not the kind"]);
    let sample = recorded(&live, &row);
    assert_eq!(sample.outcome, Outcome::Proposed);
    assert_eq!(sample.reason_code, "eligible");
}

/// The shipped writer order preserves the stop at Sol's existing quota floor.
#[test]
fn shipped_model_does_not_start_at_the_ceiling() {
    let mut shipped: toml::Table = include_str!("../../../../../../../deploy/feeder/policy.toml")
        .parse()
        .unwrap();
    // Keep this fixture focused on the deployed model order and quota floor.
    shipped.remove("landing_backlog_max");
    shipped.remove("open_pr_bound");
    shipped["max_writers"]
        .as_table_mut()
        .unwrap()
        .insert("tower-1".into(), 1.into());
    let mut live = Live::new("tower-1", "");
    fs::write(&live.options.policy, toml::to_string(&shipped).unwrap()).unwrap();
    live.options.local_quota = |_, _| {
        Ok(json!([
            {"provider":"codex","window_key":"weekly","remaining_percentage":10,"created_at":TICK}
        ]))
    };
    live.options.open_pulls = |_, _| Ok(0);
    live.options.landing_backlog = |_, _, _| Default::default();
    let row = live.decide();
    assert_eq!(row["reason"], "provider_quota", "{row}");
    assert_eq!(
        row["writer_selection"]["skipped"][0],
        json!({
            "model": "gpt-6.2-sol", "reason": "ceiling"
        })
    );
    assert!(row["would_start"].is_null(), "{row}");
    assert_eq!(
        recorded(&live, &row).writer_selection,
        row["writer_selection"]
    );
}
