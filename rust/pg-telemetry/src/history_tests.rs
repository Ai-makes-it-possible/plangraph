//! The history reports over the fixture rows, computed without a database at a fixed time.
use chrono::{DateTime, Utc};
use serde_json::{json, Value};

#[path = "../tests/history/clock.rs"]
mod clock;

use crate::snapshot::{assemble, AlertRow, Detail, ItemRow, Snapshot};

const FIXTURE: &str = include_str!("../tests/history/fixture.json");
const EXPECTED: &str = include_str!("../tests/history/expected.json");
const HISTORY: [&str; 4] = [
    "q_keeper_flow_history",
    "q_wip_age",
    "q_operator_starvation",
    "q_graph_hygiene",
];

fn base() -> DateTime<Utc> {
    "2026-03-01T12:00:00Z".parse().unwrap()
}

/// The fixture as one snapshot taken at the base second.
fn fixture() -> Snapshot {
    let data: Value = serde_json::from_str(FIXTURE).unwrap();
    let text = |row: &Value, field: &str| row[field].as_str().map(|v| clock::fill(v, base()));
    let items = data["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let key = text(row, "key").unwrap();
            ItemRow {
                project: key.split(':').next().unwrap().into(),
                key,
                kind: Some(text(row, "kind").unwrap_or_else(|| "lane".into())),
                state: text(row, "state").unwrap_or_else(|| "open".into()),
                operator: row["operator"] == true,
                priority: row["priority"].as_i64().unwrap_or(0),
                estimate: None,
                detail: Detail {
                    wait: text(row, "wait"),
                    claimed_by: text(row, "claimed_by"),
                    lease_until: text(row, "lease_until"),
                    updated_at: text(row, "updated_at"),
                    created_at: text(row, "created_at"),
                    corrects: text(row, "corrects"),
                    text: [
                        text(row, "note"),
                        text(row, "description"),
                        text(row, "done_criteria"),
                    ],
                },
            }
        })
        .collect();
    let list = |name: &str| data[name].as_array().unwrap().clone();
    let cell = |row: &Value, at: usize| clock::fill(row[at].as_str().unwrap(), base());
    let edges = list("edges")
        .iter()
        .map(|row| (cell(row, 0), cell(row, 1)))
        .collect();
    let events = list("events")
        .iter()
        .map(|row| (Some(cell(row, 0)), cell(row, 1), cell(row, 2), None))
        .collect();
    let alerts = list("alerts")
        .iter()
        .map(|row| AlertRow {
            kind: text(row, "kind").unwrap(),
            key: text(row, "key"),
            code: text(row, "code"),
            msg: text(row, "msg"),
            first_seen: None,
            last_seen: text(row, "last_seen"),
            n: row["n"].as_i64().unwrap_or(1),
            state: text(row, "state").unwrap_or_else(|| "open".into()),
        })
        .collect();
    assemble(base(), items, edges, events, alerts)
}

/// The four history reports, with the fixture offsets put back.
fn report(snapshot: &Snapshot, since: Option<DateTime<Utc>>) -> Value {
    let all = crate::report_snapshot(snapshot, since).unwrap();
    let mut out = json!({});
    for name in HISTORY {
        out[name] = all[name].clone();
    }
    clock::normalize(&mut out, base(), 0, &clock::ECHOED);
    out
}

#[test]
fn every_history_field_matches_the_reference_values() {
    let expected: Value = serde_json::from_str(EXPECTED).unwrap();
    let found = report(&fixture(), None);
    for name in HISTORY {
        assert_eq!(found[name], expected[name], "{name}");
    }
}

#[test]
fn the_window_narrows_alert_records_and_no_gauge() {
    let full = report(&fixture(), None);
    let since = base() - chrono::Duration::seconds(900);
    let windowed = report(&fixture(), Some(since));
    let messages: Vec<_> = windowed["q_keeper_flow_history"]["value"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["msg"].clone())
        .collect();
    // Seen at -1000 is before the window, -900 is on it.
    assert_eq!(messages, [json!("no time"), json!("on the boundary")]);
    assert_eq!(
        windowed["q_keeper_flow_history"]["value"]["hidden"]["findings"],
        1
    );
    for name in &HISTORY[1..] {
        assert_eq!(windowed[name], full[name], "{name}");
    }
    for gauge in ["stalled", "critical_idle"] {
        assert_eq!(
            windowed["q_keeper_flow_history"]["value"][gauge],
            full["q_keeper_flow_history"]["value"][gauge]
        );
    }
}

fn detail<'a>(snapshot: &'a mut Snapshot, key: &str) -> &'a mut Detail {
    snapshot.details.get_mut(key).unwrap()
}

#[test]
fn thresholds_are_inclusive_where_the_reference_includes_them() {
    let mut snapshot = fixture();
    let at = |offset| Some(clock::stamp(base(), offset));
    detail(&mut snapshot, "a:CLAIM").lease_until = at(900);
    detail(&mut snapshot, "a:LEASE_FAR").lease_until = at(901);
    detail(&mut snapshot, "a:REVIEW").updated_at = at(-14400);
    detail(&mut snapshot, "a:REVIEW_FRESH").updated_at = at(-14401);
    detail(&mut snapshot, "a:ASK").created_at = at(-7200);
    let found = report(&snapshot, None);
    let rows = &found["q_wip_age"]["value"]["items"];
    let flag = |key: &str, name: &str| {
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["key"] == key);
        row.unwrap()[name].clone()
    };
    assert_eq!(flag("a:CLAIM", "lease_expiring"), true);
    assert_eq!(flag("a:LEASE_FAR", "lease_expiring"), false);
    assert_eq!(flag("a:REVIEW", "review_overdue"), false);
    assert_eq!(flag("a:REVIEW_FRESH", "review_overdue"), true);
    let idle = &found["q_keeper_flow_history"]["value"]["critical_idle"];
    let keys: Vec<_> = idle
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["key"].clone())
        .collect();
    // a:ASK sits exactly on the stall age, which does not count as idle.
    assert_eq!(keys, [json!("a:IDLE"), json!("a:REVIEW_FRESH")]);
}

#[test]
fn a_duplicate_key_is_reported_with_its_count() {
    let row = || ItemRow {
        key: "a:TWICE".into(),
        project: "a".into(),
        kind: Some("goal".into()),
        state: "open".into(),
        ..ItemRow::default()
    };
    let snapshot = assemble(base(), vec![row(), row()], vec![], vec![], vec![]);
    let problems = &report(&snapshot, None)["q_graph_hygiene"]["value"];
    assert_eq!(
        problems,
        &json!([{"code": "dup_key", "key": "a:TWICE", "msg": "key appears 2 times"}])
    );
}

/// The answers the reference pattern gave for each text.
#[test]
fn the_wait_pattern_answers_as_the_reference_does() {
    let pattern = super::wait_pattern().unwrap();
    for (text, expected) in [
        ("waiting_on: operator", true),
        ("waiting_on: OS-12", true),
        ("waiting_on: operator-sync", false),
        ("IDLE operator", true),
        ("IDLE until the operator answers", true),
        ("Status: IDLE for OS-7-B", true),
        ("idle for team-operator", false),
        ("we are waiting on the operator", true),
        ("Not waiting on operator", false),
        ("no one is waiting on the operator", false),
        ("waiting on operator sign-off not required", false),
        ("waiting on the operator, not urgent yet", true),
        ("waiting on operator not confirmed", true),
        ("note.\n- IDLE: an operator", true),
        ("the operator reviews it", false),
        ("waiting on OS-9 approval isn't needed", true),
        ("waiting on review from operator_x", false),
        ("waiting_on: ", false),
        ("Plan: waiting_on: operator-123", true),
    ] {
        assert_eq!(pattern.is_match(text).unwrap(), expected, "{text:?}");
    }
}
