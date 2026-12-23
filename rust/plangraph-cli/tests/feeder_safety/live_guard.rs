//! What is read again around a start, and what the start record and the budgets must hold.

use super::feeder_safety_support::MARKER;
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
    for (during, reason) in [
        (format!(": > {MARKER}\n"), "kill_switch"),
        (format!("printf '{off}' > {SETTING}\n"), "setting_off"),
        (other_writer.to_owned(), "max_writers"),
    ] {
        let feeder = live_computer();
        feeder.write(SETTING, &one_writer);
        feeder.write("on-dispatch", format!("cd \"$HOME\"\n{during}"));
        let (_, row) = scheduled(&feeder);
        assert_eq!(row["reason"], reason, "{row}");
        assert!(!feeder.at("spawns").exists(), "{reason}");
        assert_eq!(feeder.rows("releases").len(), 2, "{reason}");
        let writes = fs::read_to_string(feeder.at("backoff-writes")).unwrap();
        assert!(writes.contains(r#""outcome":"capacity""#), "{writes}");
    }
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
    let row: Value = super::feeder_safety_support::tick_row(&output);
    assert_eq!(row["reason"], "starts_per_hour:1/1", "{row}");
}
