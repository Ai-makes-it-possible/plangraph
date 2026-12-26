#![cfg(target_os = "linux")]

#[allow(dead_code)]
mod feeder_safety_support;

use feeder_safety_support::{Feeder, FIXED_FACTS, JOURNAL};
use serde_json::Value;

const HOST: &str = "fixture-feeder";
const INVALID_READY: &str = "not JSON";
const EMPTY_READY: &str = r#"{"items":[]}"#;

fn tick_response(ready_reply: &str, status: u16) -> (Feeder, i32, Value) {
    let feeder = Feeder::new(HOST);
    feeder.write("ready.json", ready_reply);
    feeder.write("ready-status", status.to_string());
    let (exit, row) = feeder.feed("", FIXED_FACTS);
    assert_eq!(feeder.rows(JOURNAL), std::slice::from_ref(&row));
    for effect in ["claims", "releases", "spawns"] {
        assert!(!feeder.at(effect).exists(), "unexpected {effect}: {row}");
    }
    (feeder, exit, row)
}

fn tick(ready_reply: &str) -> (Feeder, i32, Value) {
    tick_response(ready_reply, 200)
}

#[test]
fn empty_204_from_ready_requires_json_and_records_transport_metadata() {
    let (_, exit, row) = tick_response("", 204);
    assert_eq!(exit, 2, "{row}");
    assert_eq!(row["error"], true, "{row}");
    let reason = row["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("keeper response missing required JSON: route=ready status=204 "),
        "{row}"
    );
    assert!(reason.contains("content_type= body_bytes=0"), "{row}");
}

#[test]
fn invalid_keeper_json_records_one_error_event() {
    let (_, exit, row) = tick(INVALID_READY);
    assert_eq!(exit, 2, "{row}");
    assert_eq!(row["decision"], "refused", "{row}");
    assert_eq!(row["error"], true, "{row}");
    assert_eq!(row["host"], HOST, "{row}");
    assert_eq!(row["finding"], "no_progress", "{row}");
    let reason = row["reason"].as_str().expect("recorded error reason");
    assert!(
        reason.starts_with("keeper response invalid JSON: route=ready status=200 "),
        "{row}"
    );
    assert!(reason.contains("content_type=application/json"), "{row}");
    assert!(reason.contains("body_bytes=8"), "{row}");
    assert_eq!(row["dry_run"], false, "{row}");
    chrono::DateTime::parse_from_rfc3339(row["at"].as_str().expect("recorded event time"))
        .expect("RFC 3339 event time");
}

#[test]
fn successful_empty_keeper_reply_records_only_an_idle_event() {
    let (_, exit, row) = tick(EMPTY_READY);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["decision"], "idle", "{row}");
    assert_eq!(row["reason"], "no_eligible_item", "{row}");
    assert_eq!(row["host"], HOST, "{row}");
    assert!(row.get("error").is_none(), "{row}");
    assert!(row.get("finding").is_none(), "{row}");
}

fn oversight_inbox(feeder: &Feeder) -> Vec<Value> {
    let run = feeder
        .command()
        .args(["oversight", "run", "--check", "feeder.error"])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "oversight run --check feeder.error exited {}: {}",
        run.status,
        String::from_utf8_lossy(&run.stderr)
    );
    let output = String::from_utf8(run.stdout).unwrap();
    let mut lines = output.lines();
    assert_eq!(lines.next(), Some("OVERSIGHT checked=1 blind=0 dropped=0"));
    assert!(
        lines
            .last()
            .is_some_and(|line| line.starts_with("FINDINGS unchanged=")),
        "{output}"
    );
    let inbox = feeder
        .command()
        .args(["oversight", "inbox", "--role", "overseer", "--json"])
        .output()
        .unwrap();
    assert!(
        inbox.status.success(),
        "{}",
        String::from_utf8_lossy(&inbox.stderr)
    );
    let stdout = String::from_utf8(inbox.stdout).unwrap();
    serde_json::from_str(stdout.lines().last().expect("oversight inbox JSON")).unwrap()
}

#[test]
fn invalid_keeper_json_raises_one_oversight_alarm() {
    let (feeder, exit, row) = tick(INVALID_READY);
    assert_eq!(exit, 2, "{row}");
    let alarms = oversight_inbox(&feeder);
    assert_eq!(alarms.len(), 1, "{alarms:?}");
    let alarm = &alarms[0];
    assert_eq!(alarm["check"], "feeder.error", "{alarm}");
    assert_eq!(alarm["host"], HOST, "{alarm}");
    assert_eq!(alarm["count"], 1, "{alarm}");
}

#[test]
fn successful_empty_keeper_reply_raises_no_oversight_alarm() {
    let (feeder, exit, row) = tick(EMPTY_READY);
    assert_eq!(exit, 0, "{row}");
    let alarms = oversight_inbox(&feeder);
    assert!(alarms.is_empty(), "{alarms:?}");
}

/// A refused settings file ends every tick before it decides; the alarm must still come.
#[test]
fn a_feeder_that_only_fails_for_fifteen_minutes_raises_one_alarm() {
    let feeder = Feeder::new(HOST);
    feeder.write("fixture.env", "PG_LEASE_S=1\nPG_LEASE_S=2\n");
    // A bus that takes no line at first: the alarm is the only finding.
    let client = "../code/plangraph/tools/fleet-msg";
    std::fs::create_dir_all(feeder.at("code/plangraph/tools")).unwrap();
    feeder.script(client, "exit 1");
    feeder.script("fleet-name", r#"echo "$1""#);
    let tick = || {
        let args = ["feed", "--once", "--dry-run", "--record-shadow"];
        let output = feeder.command().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
    };
    let shadow = feeder.at(".local/state/plangraph/feeder/shadow.json");
    tick();
    let mut rows: Vec<Value> = serde_json::from_slice(&std::fs::read(&shadow).unwrap()).unwrap();
    assert_eq!(rows[0]["reason"], "duplicate env key PG_LEASE_S on line 2");
    assert!(oversight_inbox(&feeder).is_empty());
    rows[0]["at"] = (rows[0]["at"].as_i64().unwrap() - 960).into();
    std::fs::write(&shadow, serde_json::to_vec(&rows).unwrap()).unwrap();
    tick();
    let alarms = oversight_inbox(&feeder);
    assert_eq!(alarms.len(), 1, "{alarms:?}");
    assert_eq!(alarms[0]["check"], "feeder.error", "{alarms:?}");
    let summary = alarms[0]["summary"].as_str().unwrap();
    assert!(
        summary.contains("duplicate env key PG_LEASE_S"),
        "{summary}"
    );
    // A bus client that confirms the line: an unconfirmed urgent line stays open until sent.
    feeder.script(client, "echo 'sent 1f seq=1'");
    // One tick that decides again clears the alarm, though no live event is ever written.
    let mut rows: Vec<Value> = serde_json::from_slice(&std::fs::read(&shadow).unwrap()).unwrap();
    let mut good = rows.last().unwrap().clone();
    good["error"] = false.into();
    rows.push(good);
    std::fs::write(&shadow, serde_json::to_vec(&rows).unwrap()).unwrap();
    for _ in 0..3 {
        oversight_inbox(&feeder);
    }
    let left = oversight_inbox(&feeder);
    assert!(left.iter().all(|row| row["state"] == "cleared"), "{left:?}");
}
