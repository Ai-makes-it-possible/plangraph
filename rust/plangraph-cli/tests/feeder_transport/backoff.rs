use super::feeder_safety_support::{tick_row, Feeder, FIXED_FACTS, MARKER, STATE};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const SPAWNED: &str = r#"{"run_id":"run-1","status":"running"}"#;

/// A Keeper projection: the given fields per item, with the shared limits.
fn budget(items: Value) -> String {
    json!({"limits":{"starts_per_hour":2,"stop_after":3,"delay_minutes":[10,30,90]},
           "items":items})
    .to_string()
}

fn held(reason: &str, count: u64, streak: u64) -> Value {
    json!({"eligible":false,"reason":reason,"count":count,"streak":streak,
           "next_eligible":"2027-01-15T08:00:00Z","unresolved":[]})
}

/// The attempt records the feeder keeps until the Keeper confirms their settlement.
fn attempts(f: &Feeder) -> Vec<Value> {
    std::fs::read_dir(f.at(STATE))
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("attempt-"))
        .map(|entry| serde_json::from_slice(&std::fs::read(entry.path()).unwrap()).unwrap())
        .collect()
}

fn spawns(f: &Feeder) -> usize {
    std::fs::read_to_string(f.at("spawns"))
        .unwrap()
        .lines()
        .count()
}

fn writes(f: &Feeder) -> Vec<Value> {
    if f.at("backoff-writes").exists() {
        f.rows("backoff-writes")
    } else {
        Vec::new()
    }
}

fn ops(f: &Feeder) -> Vec<String> {
    writes(f)
        .iter()
        .map(|row| row["op"].as_str().unwrap().to_owned())
        .collect()
}

/// Each reserved key is settled exactly once, under the reservation's attempt ID.
fn assert_settled_once(f: &Feeder, outcome: &str) {
    let rows = writes(f);
    let mut keys = Vec::new();
    for row in rows.iter().filter(|row| row["op"] == "settle") {
        assert_eq!(row["attempt"], rows[0]["attempt"], "{row}");
        assert_eq!(row["outcome"], outcome, "{row}");
        keys.push(row["key"].as_str().unwrap());
    }
    keys.sort_unstable();
    assert_eq!(keys, ["plangraph:AAA-1", "plangraph:AAA-2"]);
}

#[test]
fn feeder_backoff_dry_run_reports_shared_counts_without_starting() {
    let dry = [FIXED_FACTS, &["--dry-run"]].concat();
    let projection = budget(json!({
        "plangraph:AAA-1":held("feeder_hour_limit", 2, 0),
        "plangraph:AAA-2":{"eligible":true,"count":1,"streak":1,"reason":null},
    }));
    for host in ["host-a", "host-b"] {
        let f = Feeder::new(host);
        f.write("backoff.json", &projection);
        let (code, row) = f.feed(SPAWNED, &dry);
        assert_eq!(
            (code, &row["decision"]),
            (0, &json!("would_spawn")),
            "{row}"
        );
        assert_eq!(row["item_key"], "plangraph:AAA-2");
        let items = &row["backoff"]["items"];
        assert_eq!(items["plangraph:AAA-1"]["count"], 2, "{row}");
        assert_eq!(items["plangraph:AAA-1"]["reason"], "feeder_hour_limit");
        assert_eq!(items["plangraph:AAA-2"]["count"], 1);
        assert_eq!(items["plangraph:AAA-2"]["would_be_count"], 2);
        assert_eq!(row["backoff"]["limits"]["starts_per_hour"], 2);
        assert_eq!(row["skipped"][0]["next_eligible"], "2027-01-15T08:00:00Z");

        // The kill switch is ignored by the preview and holds the production tick.
        f.write(MARKER, "");
        let (_, preview) = f.feed(SPAWNED, &dry);
        assert_eq!(preview["kill_switch_ignored"], true, "{preview}");
        assert_eq!(preview["backoff"], row["backoff"]);
        let (_, live) = f.feed(SPAWNED, FIXED_FACTS);
        assert_eq!(live["decision"], "refused", "{live}");
        std::fs::remove_file(f.at(MARKER)).unwrap();

        // A stop holds every item; a resource refusal is listed beside the counts.
        f.write(
            "backoff.json",
            budget(json!({"plangraph:AAA-1":held("feeder_stopped", 1, 3),
                          "plangraph:AAA-2":held("feeder_retry_delay", 1, 1)})),
        );
        let (_, stopped) = f.feed(SPAWNED, &dry);
        assert_eq!(stopped["decision"], "idle", "{stopped}");
        assert_eq!(stopped["backoff"]["items"]["plangraph:AAA-1"]["streak"], 3);
        f.write("backoff.json", &projection);
        let policy = std::fs::read_to_string(f.at("policy.toml")).unwrap();
        let floor = policy.replace("disk_floor_bytes = 1\n", "disk_floor_bytes = 99000000000\n");
        f.write("policy.toml", floor);
        let (_, full) = f.feed(SPAWNED, &dry);
        assert_eq!(full["decision"], "refused", "{full}");
        assert_eq!(full["refusals"], json!(["disk"]), "{full}");
        assert_eq!(full["backoff"]["items"]["plangraph:AAA-2"]["count"], 1);

        f.write("policy.toml", policy);
        f.write("backoff-down", "");
        let (_, down) = f.feed(SPAWNED, &dry);
        assert_eq!(down["decision"], "refused", "{down}");
        assert!(
            down["refusals"]
                .as_array()
                .unwrap()
                .iter()
                .any(|reason| reason
                    .as_str()
                    .unwrap()
                    .starts_with("feeder_backoff_unavailable:")),
            "{down}"
        );
        for untouched in ["claims", "spawns", "backoff-writes"] {
            assert!(!f.at(untouched).exists(), "{untouched}");
        }
        assert!(attempts(&f).is_empty());
    }
}

#[test]
fn feeder_backoff_live_reserves_before_spawn_and_reconciles() {
    let f = Feeder::new("dell");
    let (code, row) = f.feed(SPAWNED, FIXED_FACTS);
    assert_eq!((code, &row["decision"]), (0, &json!("spawned")), "{row}");
    let at_spawn: Vec<String> = f
        .rows("writes-at-spawn")
        .iter()
        .map(|row| row["op"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(at_spawn, ["reserve", "dispatch"]);
    // The fixture's two items share one batch start, and each settles on its own.
    assert_eq!(
        writes(&f)[0]["members"],
        json!([{"key":"plangraph:AAA-1","epoch":11},{"key":"plangraph:AAA-2","epoch":22}])
    );
    assert_eq!(attempts(&f)[0]["run_id"], "run-1");

    f.write("ready.json", r#"{"items":[]}"#);
    f.write(
        "runs.json",
        r#"{"runs":[{"run_id":"run-1","role":"implement","status":"completed","ended":2.0,"exit_code":0,"item_key":"plangraph:AAA-1","item_keys":["plangraph:AAA-1","plangraph:AAA-2"]}]}"#,
    );
    f.feed(SPAWNED, FIXED_FACTS);
    assert_eq!(ops(&f), ["reserve", "dispatch", "settle", "settle"]);
    assert_settled_once(&f, "success");
    assert!(attempts(&f).is_empty(), "confirmed settlements are pruned");

    // Known pre-model refusals release the claims; only capacity uses no start.
    for (reason, outcome) in [("host_memory_floor", "capacity"), ("bad_card", "failure")] {
        let f = Feeder::new("dell");
        let receipt = json!({"run_id":"run-2","status":"refused","reason":reason}).to_string();
        let (_, row) = f.feed(&receipt, FIXED_FACTS);
        assert_eq!(row["decision"], "refused", "{row}");
        assert_settled_once(&f, outcome);
        assert_eq!(writes(&f)[2]["reason"], reason);
        assert_eq!(writes(&f)[3]["reason"], reason);
        assert_eq!(writes(&f).len(), 4);
        assert_eq!(f.rows("releases").len(), 2);
        assert!(attempts(&f).is_empty());
    }

    // A lost reservation reply starts nothing and is settled by the next tick.
    let f = Feeder::new("dell");
    f.write("reserve-lost", "");
    let (_, row) = f.feed(SPAWNED, FIXED_FACTS);
    assert_eq!(row["decision"], "refused", "{row}");
    assert!(!f.at("spawns").exists());
    assert_eq!(f.rows("releases").len(), 2);
    assert_eq!(attempts(&f).len(), 1);
    f.write("ready.json", r#"{"items":[]}"#);
    f.feed(SPAWNED, FIXED_FACTS);
    assert_eq!(writes(&f)[1]["abandoned"], true);
    assert_eq!(writes(&f)[1]["outcome"], "capacity");
    assert!(attempts(&f).is_empty());

    // An unknown outcome stays reserved: the restarted feeder does not launch again.
    let f = Feeder::new("dell");
    let (_, row) = f.feed("not JSON", FIXED_FACTS);
    assert_eq!(row["decision"], "refused", "{row}");
    f.write(
        "backoff.json",
        budget(
            json!({"plangraph:AAA-1":held("feeder_attempt_unresolved", 1, 0),
                      "plangraph:AAA-2":held("feeder_attempt_unresolved", 1, 0)}),
        ),
    );
    let (_, row) = f.feed(SPAWNED, FIXED_FACTS);
    assert_eq!(row["decision"], "idle", "{row}");
    assert_eq!(spawns(&f), 1);
    assert_eq!(ops(&f), ["reserve", "dispatch"]);
    assert!(!f.at("releases").exists());
    assert_eq!(attempts(&f).len(), 1);
}

#[test]
fn feeder_backoff_recovers_a_bound_dispatch_without_relaunch() {
    let f = Feeder::new("dell");
    let mut command = f.mechanical_command(FIXED_FACTS);
    let output = command.env("FIXTURE_RECEIPT", "not JSON").output().unwrap();
    assert_eq!(tick_row(&output)["decision"], "refused");
    let card = std::fs::read(f.at("card-at-spawn")).unwrap();
    let card: Value = serde_json::from_slice(&card).unwrap();
    let status = card["writer_status_path"].as_str().unwrap();
    let digest: String = Sha256::digest(status.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        writes(&f)[1]["status"],
        digest,
        "the launched writer's path"
    );
    f.write("ready.json", r#"{"items":[]}"#);
    f.feed(SPAWNED, FIXED_FACTS);
    assert_eq!(
        ops(&f),
        ["reserve", "dispatch"],
        "no evidence, no settlement"
    );

    // The inventory later shows the run bound to the reserved status identity.
    f.write(
        "runs.json",
        json!({"runs":[{"run_id":"run-late","role":"implement","status":"failed","ended":2.0,
            "exit_code":7,"reason":"check_failed","writer_status_path":status,
            "item_key":card["item_key"],"item_keys":card["item_keys"]}]})
        .to_string(),
    );
    for _ in 0..2 {
        f.feed(SPAWNED, FIXED_FACTS);
    }
    assert_eq!(ops(&f), ["reserve", "dispatch", "settle", "settle"]);
    assert_settled_once(&f, "failure");
    assert_eq!(spawns(&f), 1);
    assert!(attempts(&f).is_empty());
    assert!(!f.at("releases").exists(), "a settlement moves no claim");
}

/// Repeated target CPU refusals release every reservation without spending a start.
#[test]
fn feeder_backoff_settles_cpu_receipts_as_capacity() {
    let f = Feeder::new("dell");
    for reason in [
        "cpu_short: some avg60 20.00 >= 20.00 percent",
        "cpu_load: load 0.90 per cpu >= 0.80",
        "cpu_short: some avg60 25.00 >= 20.00 percent",
        "cpu_load: load 1.30 per cpu >= 0.80",
    ] {
        let previous = writes(&f).len();
        let receipt = json!({"run_id":"run-cpu","status":"refused","error":reason});
        let (_, row) = f.feed(&receipt.to_string(), FIXED_FACTS);
        assert_eq!(row["decision"], "refused", "{row}");
        let rows = writes(&f);
        let attempt = &rows[previous];
        let settled = &rows[previous + 2..];
        assert_eq!(settled.len(), 2, "{settled:?}");
        for row in settled {
            assert_eq!(row["op"], "settle");
            assert_eq!(row["attempt"], attempt["attempt"]);
            assert_eq!(row["outcome"], "capacity");
            assert_eq!(row["reason"], reason);
        }
        assert!(attempts(&f).is_empty());
    }
    assert_eq!(f.rows("releases").len(), 8);
    let (_, row) = f.feed(SPAWNED, FIXED_FACTS);
    assert_eq!(row["decision"], "spawned", "{row}");
}
