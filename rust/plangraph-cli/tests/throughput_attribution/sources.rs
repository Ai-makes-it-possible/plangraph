//! Every missing source is named while the others still give their rows.
use super::fixture::Queue;
use serde_json::{json, Value};
use std::{fs, process::Command};

const WINDOW: [&str; 2] = ["2026-11-21T11:00:00Z", "2026-11-21T12:00:00Z"];

/// Run one collection with extra settings; it must succeed.
fn collect(queue: &Queue, window: [&str; 2], env: &[(&str, &str)]) -> Value {
    let mut command: Command = queue.cli();
    command
        .args(["collect", "fixture/repo", "fixture", "main", "keeper.json"])
        .args(window)
        .envs(env.iter().copied());
    let result = command.output().unwrap();
    assert!(result.status.success(), "{result:?}");
    serde_json::from_slice(&result.stdout).unwrap()
}

/// The sum of one column of the hourly rows.
fn sum(queue: &Queue, query: &str) -> i64 {
    queue.db().query_row(query, [], |row| row.get(0)).unwrap()
}

#[test]
fn unset_and_unreadable_sources_are_named_and_the_rest_still_gives_rows() {
    let queue = Queue::new();
    fs::remove_file(queue.path("keeper.json")).unwrap();
    let output = collect(&queue, WINDOW, &[]);
    let sources = &output["sources"];
    assert_eq!(sources["writer_records"], json!({"state":"not_set"}));
    assert_eq!(sources["quota"], json!({"state":"not_set"}));
    assert_eq!(sources["keeper_snapshot"], json!({"state":"unreadable"}));
    assert_eq!(sources["forge_lookup"], json!({"state":"ok"}));
    assert_eq!(sources["weekly_ci"], json!({"state":"not_set"}));
    assert!(sum(&queue, "SELECT SUM(commits) FROM throughput_hourly") > 0);
    assert_eq!(
        sum(&queue, "SELECT COUNT(*) FROM throughput_landing_membership"),
        2
    );
    // The hour has no item count; it is not a measured zero.
    assert_eq!(sum(&queue, "SELECT COUNT(*) FROM throughput_items_gap"), 1);
}

#[test]
fn a_later_snapshot_fills_the_hours_collected_without_one() {
    let queue = Queue::new();
    let item = json!({"project":"fixture","key":"fixture:DONE","state":"done",
        "done_at":"2026-11-21T11:05:00Z"});
    // A snapshot older than the window end cannot serve the tick.
    fs::write(
        queue.path("keeper.json"),
        json!({"generated":"2026-11-21T11:30:00Z","items":[item]}).to_string(),
    )
    .unwrap();
    let output = collect(&queue, WINDOW, &[]);
    assert_eq!(
        output["sources"]["keeper_snapshot"],
        json!({"state":"stale","last":"2026-11-21"})
    );
    queue.snapshot(json!([item]));
    let later = ["2026-11-21T20:00:00Z", "2026-11-21T21:00:00Z"];
    let output = collect(&queue, later, &[]);
    assert_eq!(output["sources"]["keeper_snapshot"], json!({"state":"ok"}));
    assert_eq!(sum(&queue, "SELECT COUNT(*) FROM throughput_items_gap"), 0);
    assert_eq!(
        sum(&queue, "SELECT SUM(items_closed) FROM throughput_hourly"),
        1
    );
    assert_eq!(
        sum(&queue, "SELECT SUM(items_closed) FROM throughput_daily"),
        1
    );
}

#[test]
fn empty_old_and_broken_record_and_quota_sources_never_fail_the_tick() {
    let queue = Queue::new();
    fs::create_dir(queue.path("runs")).unwrap();
    fs::write(queue.path("quota.json"), "[]").unwrap();
    let env = [
        ("PLANGRAPH_THROUGHPUT_RUNS", "runs"),
        ("PLANGRAPH_THROUGHPUT_QUOTA", "quota.json"),
    ];
    let state = |name: &str| collect(&queue, WINDOW, &env)["sources"][name].clone();
    assert_eq!(state("writer_records"), json!({"state":"empty"}));
    assert_eq!(state("quota"), json!({"state":"empty"}));

    fs::create_dir(queue.path("runs/old")).unwrap();
    fs::write(
        queue.path("runs/old/record.json"),
        json!({"run_id":"old","run_kind":"native-codex","started":"2026-11-18T10:00:00Z"})
            .to_string(),
    )
    .unwrap();
    fs::write(
        queue.path("quota.json"),
        r#"[{"created_at":"2026-11-20T00:00:00Z"}]"#,
    )
    .unwrap();
    assert_eq!(
        state("writer_records"),
        json!({"state":"stale","last":"2026-11-18"})
    );
    assert_eq!(state("quota"), json!({"state":"stale","last":"2026-11-20"}));

    fs::create_dir(queue.path("runs/broken")).unwrap();
    fs::write(queue.path("runs/broken/record.json"), "{").unwrap();
    fs::write(queue.path("quota.json"), "{").unwrap();
    assert_eq!(
        state("writer_records"),
        json!({"state":"unreadable","last":"2026-11-18"})
    );
    assert_eq!(state("quota"), json!({"state":"unreadable"}));
    let missing = [("PLANGRAPH_THROUGHPUT_RUNS", "quota.json")];
    assert_eq!(
        collect(&queue, WINDOW, &missing)["sources"]["writer_records"]["state"],
        "unreadable"
    );
}

#[test]
fn a_tick_whose_lookups_all_fail_names_the_forge() {
    let queue = Queue::new();
    queue.disable_forge();
    let output = collect(&queue, WINDOW, &[]);
    assert_eq!(
        output["sources"]["forge_lookup"],
        json!({"state":"unreadable"})
    );
}
