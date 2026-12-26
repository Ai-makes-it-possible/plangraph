//! What is read right before a start, and what the start record and the budgets must hold.

use super::feeder_safety_support::{tick_row, Feeder, MARKER};
use super::live::{live_computer, scheduled, starts, ON, POLICY, SETTING};
use serde_json::{json, Value};
use std::fs;

const RECORD: &str = ".local/state/plangraph/feeder/starts.jsonl";

/// What a person does while the Keeper answers the dispatch still stops the writer: the claims
/// and the reserved start go back.
#[test]
fn a_hold_set_during_dispatch_stops_the_spawn() {
    let other_writer = concat!(
        "/bin/mkdir -p .local/state/routing/launch/sessions\n",
        r#"printf '{"name":"writer","session_name":"hand","host":"fixture-writer","pid":1}' "#,
        "> .local/state/routing/launch/sessions/hand.json\n",
    );
    let one_writer = ON.replace("writers = 2", "writers = 1");
    let off = one_writer.replace("live = true", "live = false");
    // A launcher registers its writer with the spawner before it writes a session record.
    let registered = concat!(
        r#"printf '{"runs":[{"run_id":"run-hand","run_kind":"fleet-session","role":"writer","#,
        r#""status":"running","host":"fixture-writer"}]}' > runs.json"#,
        "\n",
    );
    for (during, reason) in [
        (format!(": > {MARKER}\n"), "kill_switch"),
        (format!("printf '{off}' > {SETTING}\n"), "setting_off"),
        (other_writer.to_owned(), "max_writers"),
        (registered.to_owned(), "max_writers"),
        (
            "/bin/cp elsewhere deploy/feeder/policy.toml\n".to_owned(),
            "not_the_live_host:other",
        ),
        (
            "printf 'broken' > runs.json\n".to_owned(),
            "writers_unreadable",
        ),
    ] {
        let feeder = live_computer();
        feeder.write(SETTING, &one_writer);
        let policy = fs::read_to_string(feeder.at("policy.toml")).unwrap();
        feeder.write("elsewhere", format!("live_host = \"other\"\n{policy}"));
        feeder.write("on-dispatch", format!("cd \"$HOME\"\n{during}"));
        let (exit, row) = scheduled(&feeder);
        assert_stopped(&feeder, &row, reason);
        // A listing that cannot be read is a fault; a hold is not.
        let fault = reason == "writers_unreadable";
        assert_eq!(exit, if fault { 2 } else { 0 }, "{row}");
    }
}

/// A writer that arrives during dispatch can fill the policy cap before the local cap.
#[test]
fn the_policy_cap_still_holds_after_dispatch() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    feeder.write(
        "on-dispatch",
        concat!(
            "cd \"$HOME\"\n",
            r#"printf '{"runs":[{"run_id":"run-hand","run_kind":"fleet-session","role":"writer","#,
            r#""status":"running","host":"fixture-writer"}]}' > runs.json"#,
            "\n",
        ),
    );
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 0, "{row}");
    assert_stopped(&feeder, &row, "max_writers");
}

/// A parked writer fills the policy cap during selection even with a higher local cap.
#[test]
fn a_parked_writer_fills_the_policy_cap_before_dispatch() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    feeder.write(
        "runs.json",
        json!({"runs":[{"run_id":"run-parked","role":"implement",
        "status":"running","host":"fixture-writer","writer_place_released":true}]})
        .to_string(),
    );
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["reason"], "max_writers", "{row}");
    assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
}

/// No spawner ran, both claims are gone and the reserved start went back.
pub(super) fn assert_stopped(feeder: &Feeder, row: &Value, reason: &str) {
    assert_eq!(row["reason"], reason, "{row}");
    assert!(!feeder.at("spawns").exists(), "{reason}");
    assert!(!feeder.at("held-11").exists() && !feeder.at("held-22").exists());
    let writes = fs::read_to_string(feeder.at("backoff-writes")).unwrap();
    assert!(writes.contains(r#""outcome":"capacity""#), "{writes}");
}

/// A run that had ended holds no place, although its session record stays open; resumed, it
/// takes one.
#[test]
fn an_ended_run_resumed_takes_a_writer_place() {
    let inventory = |status: &str| {
        let run = json!({"run_id":"run-old","role":"implement","status":status,
            "host":"fixture-writer"});
        json!({"runs":[run]}).to_string()
    };
    let session = json!({"name":"writer","session_name":"hand","host":"fixture-writer",
        "run_id":"run-old","pid":1});
    for (status, decision) in [("running", "refused"), ("completed", "spawned")] {
        let feeder = live_computer();
        feeder.write(SETTING, ON.replace("writers = 2", "writers = 1"));
        feeder.write("runs.json", inventory(status));
        let ended = chrono::Utc::now().to_rfc3339();
        let ok = json!([{"role":"implement","host":"fixture-writer","exit_class":"ok",
            "started_at":ended,"ended_at":ended}]);
        feeder.write("attempts.json", ok.to_string());
        let sessions = feeder.at(".local/state/routing/launch/sessions");
        fs::create_dir_all(&sessions).unwrap();
        fs::write(sessions.join("hand.json"), session.to_string()).unwrap();
        let (_, row) = scheduled(&feeder);
        assert_eq!(row["decision"], decision, "{row}");
        if status == "running" {
            assert_eq!(row["reason"], "max_writers", "{row}");
            assert!(!feeder.at("claims").exists());
        }
    }
}

/// A run that had ended holds no place. Resumed during the dispatch it takes one; while it stays
/// ended, the session record it left open takes none.
#[test]
fn an_ended_run_resumed_during_the_dispatch_takes_a_writer_place() {
    let inventory = |status: &str| {
        let run = json!({"run_id":"run-old","role":"implement","status":status,
            "host":"fixture-writer"});
        json!({"runs":[run]}).to_string()
    };
    let session = json!({"name":"writer","session_name":"hand","host":"fixture-writer",
        "run_id":"run-old","pid":1});
    for resumed in [true, false] {
        let feeder = live_computer();
        feeder.write(SETTING, ON.replace("writers = 2", "writers = 1"));
        feeder.write("runs.json", inventory("completed"));
        let sessions = feeder.at(".local/state/routing/launch/sessions");
        fs::create_dir_all(&sessions).unwrap();
        fs::write(sessions.join("hand.json"), session.to_string()).unwrap();
        if resumed {
            feeder.write("resumed.json", inventory("running"));
            feeder.write(
                "on-dispatch",
                "/bin/cp \"$HOME/resumed.json\" \"$HOME/runs.json\"\n",
            );
        }
        let (_, row) = scheduled(&feeder);
        if resumed {
            assert_stopped(&feeder, &row, "max_writers");
        } else {
            assert_eq!(row["decision"], "spawned", "{row}");
        }
    }
}

/// The session scan before the spawn can take seconds: a hold set during it still counts.
#[test]
fn a_hold_set_during_the_session_scan_stops_the_spawn() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    feeder.script("claude", &format!(": > \"$HOME/{MARKER}\"\nprintf '[]'\n"));
    feeder.write(
        "on-dispatch",
        concat!(
            "/bin/mkdir -p \"$HOME/.local/state/routing/launch/sessions\"\n",
            r#"printf '{"name":"writer","session_name":"hand","host":"fixture-writer","session_id":"s"}' "#,
            "> \"$HOME/.local/state/routing/launch/sessions/hand.json\"\n",
        ),
    );
    let (_, row) = scheduled(&feeder);
    assert_stopped(&feeder, &row, "kill_switch");
}

/// A hold between two claims is reported with the release that failed, as an error.
#[test]
fn a_release_that_fails_under_a_hold_is_an_error() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    feeder.write("off-on-claim", "");
    feeder.write("release-down", "");
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 2, "{row}");
    let reason = row["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("kill_switch; release of plangraph:AAA-1 failed"),
        "{row}"
    );
}

/// A refused start is reported as that, not as a hold that arrived afterwards, and the answer
/// that could not be written down is named.
#[cfg(unix)]
#[test]
fn a_refused_spawn_is_not_reported_as_a_later_hold() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    feeder.write(
        "on-spawn",
        format!(": > \"$HOME/{MARKER}\"\n/bin/mv \"$HOME/{RECORD}\" \"$HOME/kept\"\n/bin/ln -s \"$HOME/kept\" \"$HOME/{RECORD}\"\n"),
    );
    let output = feeder
        .command()
        .args(["feed", "--once", "--house-rules", "rules.md"])
        .args(["--record-shadow", "--live-facts"])
        .env(
            "FIXTURE_RECEIPT",
            r#"{"run_id":"run-no","status":"refused"}"#,
        )
        .output()
        .unwrap();
    let row = tick_row(&output);
    assert_eq!(output.status.code(), Some(2), "{row}");
    let reason = row["reason"].as_str().unwrap();
    assert!(reason.starts_with("spawn failed; claim released"), "{row}");
    assert_eq!(
        row["start_record_error"], "start_record_unwritable",
        "{row}"
    );
}

/// The start is on record when the spawner runs, not only after the tick ends.
#[test]
fn the_start_is_written_down_before_the_spawner_runs() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    feeder.write(
        "on-spawn",
        format!("/bin/cp \"$HOME/{RECORD}\" \"$HOME/at-spawn\"\n"),
    );
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["decision"], "spawned", "{row}");
    let seen = feeder.rows("at-spawn");
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0]["event"], "start");
    assert_eq!(seen[0]["status_path"], starts(&feeder)[0]["status_path"]);
}

/// A start that cannot be written down does not happen, and counts as a failed start.
#[cfg(unix)]
#[test]
fn a_start_that_cannot_be_written_is_not_launched() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    feeder.write(RECORD, "");
    fs::rename(feeder.at(RECORD), feeder.at("record")).unwrap();
    std::os::unix::fs::symlink(feeder.at("record"), feeder.at(RECORD)).unwrap();
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 2, "{row}");
    assert_eq!(row["reason"], "start_record_unwritable", "{row}");
    assert!(!feeder.at("spawns").exists());
    assert_eq!(feeder.rows("releases").len(), 2);
    let writes = fs::read_to_string(feeder.at("backoff-writes")).unwrap();
    assert!(writes.contains(r#""outcome":"failure""#), "{writes}");
}

/// A spawner answer that cannot be written is named in the tick, and the writer keeps its claims.
#[cfg(unix)]
#[test]
fn an_unwritten_spawner_answer_is_named_in_the_tick() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    feeder.write(
        "on-spawn",
        format!("/bin/mv \"$HOME/{RECORD}\" \"$HOME/kept\"\n/bin/ln -s \"$HOME/kept\" \"$HOME/{RECORD}\"\n"),
    );
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["decision"], "spawned", "{row}");
    assert_eq!(
        row["start_record_error"], "start_record_unwritable",
        "{row}"
    );
    assert!(!feeder.at("releases").exists());
}

/// Used tokens and the estimates of starts that have not reported theirs add up.
#[test]
fn the_token_budget_counts_used_and_outstanding_tokens_once() {
    let now = chrono::Utc::now();
    for (run, refused) in [("run-other", true), ("run-own", false)] {
        let feeder = live_computer();
        let policy = fs::read_to_string(feeder.at(POLICY)).unwrap();
        feeder.write(POLICY, format!("token_budget_per_hour = 1000000\n{policy}"));
        feeder.write(SETTING, ON);
        let at = now.timestamp();
        let rows = [
            json!({"at":at,"event":"start","status_path":"/s","estimate_tokens":600000}),
            json!({"at":at,"event":"result","status_path":"/s","run_id":"run-own"}),
        ];
        feeder.write(RECORD, format!("{}\n{}\n", rows[0], rows[1]));
        let ended = now.to_rfc3339();
        let attempt = json!([{"role":"implement","attempt_id":run,"started_at":ended,
            "ended_at":ended,"tokens_in":600000,"tokens_out":0}]);
        feeder.write("attempts.json", attempt.to_string());
        let (_, row) = scheduled(&feeder);
        let used = if refused { 1200000 } else { 600000 };
        assert_eq!(row["limits"]["tokens_last_hour"], used, "{row}");
        assert_eq!(row["decision"] == "refused", refused, "{row}");
    }
}

/// A dry tick proposes one batch, as a real one starts one, whatever the hour still allows.
#[test]
fn a_dry_decision_proposes_one_batch() {
    for (limit, proposed) in [(1, 1), (4, 1)] {
        let feeder = live_computer();
        let policy = fs::read_to_string(feeder.at(POLICY)).unwrap();
        let two = policy.replace("fixture-writer = 1", "fixture-writer = 2");
        feeder.write(POLICY, two);
        let setting = ON.replace("starts_per_hour = 4", &format!("starts_per_hour = {limit}"));
        feeder.write(SETTING, setting);
        let ended = chrono::Utc::now().to_rfc3339();
        let ok = json!([{"role":"implement","host":"fixture-writer","exit_class":"ok",
            "started_at":ended,"ended_at":ended}]);
        feeder.write("attempts.json", ok.to_string());
        // Two items of different families: two batches.
        let ready = json!({"items":[{"key":"plangraph:AAA-1","state":"open","priority":20},
            {"key":"plangraph:BBB-1","state":"open","priority":10}]});
        feeder.write("ready.json", ready.to_string());
        let output = feeder
            .command()
            .args(["feed", "--once", "--house-rules", "rules.md"])
            .args(["--live-facts", "--readback"])
            .output()
            .unwrap();
        let row = tick_row(&output);
        assert_eq!(row["slots"], proposed, "{row}");
    }
}

/// A start already on record leaves room for one batch of the two eligible ones.
#[test]
fn a_dry_decision_counts_the_starts_on_record() {
    let feeder = live_computer();
    let policy = fs::read_to_string(feeder.at(POLICY)).unwrap();
    feeder.write(
        POLICY,
        policy.replace("fixture-writer = 1", "fixture-writer = 2"),
    );
    feeder.write(
        SETTING,
        ON.replace("starts_per_hour = 4", "starts_per_hour = 2"),
    );
    let ended = chrono::Utc::now().to_rfc3339();
    let ok = json!([{"role":"implement","host":"fixture-writer","exit_class":"ok",
        "started_at":ended,"ended_at":ended}]);
    feeder.write("attempts.json", ok.to_string());
    let ready = json!({"items":[{"key":"plangraph:AAA-1","state":"open","priority":20},
        {"key":"plangraph:BBB-1","state":"open","priority":10}]});
    feeder.write("ready.json", ready.to_string());
    let start = json!({"at":chrono::Utc::now().timestamp(),"event":"start"});
    feeder.write(RECORD, format!("{start}\n"));
    let output = feeder
        .command()
        .args(["feed", "--once", "--house-rules", "rules.md"])
        .args(["--live-facts", "--readback"])
        .output()
        .unwrap();
    let row = tick_row(&output);
    assert_eq!(row["slots"], 1, "{row}");
}

/// A readback says what the live tick would: the hourly starts are used up.
#[test]
fn a_dry_decision_states_the_used_up_start_limit() {
    let feeder = live_computer();
    feeder.write(
        SETTING,
        ON.replace("starts_per_hour = 4", "starts_per_hour = 1"),
    );
    let start = json!({"at":chrono::Utc::now().timestamp(),"event":"start"});
    feeder.write(RECORD, format!("{start}\n"));
    let output = feeder
        .command()
        .args(["feed", "--once", "--house-rules", "rules.md"])
        .args(["--live-facts", "--readback"])
        .output()
        .unwrap();
    let row = tick_row(&output);
    assert_eq!(row["reason"], "starts_per_hour:1/1", "{row}");
}
