use super::*;
use crate::oversight::config::{self, Check};
use crate::oversight::probe::Probe;
use crate::oversight::probe_fake::FakeProbe;
use std::collections::BTreeSet;

const NOW: i64 = 1_800_000_000;

/// Format a stamp `seconds` before the fixture clock.
fn ago(seconds: i64) -> String {
    DateTime::from_timestamp(NOW - seconds, 0)
        .unwrap()
        .to_rfc3339()
}

/// Serve empty views, a fresh watermark and no lanes.
fn quiet(probe: &mut FakeProbe) {
    let burn = "v1/metrics?day=2027-01-15&metric=claude_burn_index";
    for (path, body) in [
        (ALARMS, json!({"alarms":[]})),
        (QUESTIONS, json!({"questions":[]})),
        (SNAPSHOT, json!({"items":[],"activity":[]})),
        (
            WATERMARK,
            json!({"global":{"updated_at":ago(60),"age_s":60}}),
        ),
        (burn, json!({"rows":[]})),
    ] {
        probe
            .http
            .insert(path.into(), body.to_string().into_bytes());
    }
    probe.commands.insert(LANES.into(), (0, String::new()));
}

/// Serve the item view naming the item's newest event.
fn show(probe: &mut FakeProbe, key: &str, seconds: i64) {
    let body = json!({"last_activity":{"at":ago(seconds)}});
    probe.http.insert(
        format!("v1/show?key={key}&fmt=json"),
        body.to_string().into_bytes(),
    );
}

const LANES: &str = "git -C /fixture/code/plangraph for-each-ref --format=%(refname) %(committerdate:unix) refs/remotes/origin/lane/";

/// Run the check over a fixture keeper.
fn run(probe: &dyn Probe) -> Observation {
    let ctx = Context {
        check: &Check::test(ID, 1800),
        config: &config::Config::parse(config::BUILTIN).unwrap(),
        probe,
        env: &Default::default(),
        home: std::path::Path::new("/fixture"),
        host: "fixture",
        roles: &Default::default(),
        prior: Value::Null,
        now: NOW,
        heartbeat_age: None,
    };
    evaluate(&ctx).unwrap()
}

/// Keeper alarms, overdue questions and operator steps become one finding each.
#[test]
fn waiting_work_is_reported_and_proven_steps_are_quiet() {
    let guarded = "host: ws\ntested: ws probe\n```sh\nif [ \"$(hostname -s)\" != \"ws\" ]; then\n  echo \"WRONG HOST: run this on ws\"\nelse\ntrue\nfi\n```";
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    let mut serve = |path: &str, body: Value| {
        probe
            .http
            .insert(path.into(), body.to_string().into_bytes());
    };
    serve(
        "v1/alarms",
        json!({"alarms":[
            {"kind":"stall_no_event","key":"p:A","detail":"claimed","workflow_id":null},
            {"kind":"old","key":"p:O","detail":"digest row","workflow_id":"oversight"}
        ]}),
    );
    serve(
        "v1/questions?state=open",
        json!({"questions":[
            {"id":1,"key":"p:Q","deadline":ago(60)},
            {"id":2,"key":"p:Q","deadline":ago(30)},
            {"id":3,"key":"p:LATER","deadline":ago(-60)}
        ]}),
    );
    serve(
        SNAPSHOT,
        json!({"items":[
            {"key":"p:STEP","kind":"operator_task","state":"open","operator":0,"priority":1,
             "description":"host: ws\n$ true","updated_at":ago(90_000)},
            {"key":"p:GOOD","kind":"lane","state":"open","operator":true,"priority":1,
             "description":guarded,"updated_at":ago(10)},
            {"key":"p:TOP","kind":"lane","state":"open","priority":9,"owner":"o",
             "depends_on":["p:STEP"],"updated_at":ago(10)},
            {"key":"p:OLD","kind":"decision","state":"open","priority":1,
             "updated_at":ago(73 * 3600)},
            {"key":"p:DROPPED","kind":"operator_task","state":"cancelled","operator":1,
             "description":"host: ws\n$ true","updated_at":ago(90_000)},
            {"key":"p:PROVEN","kind":"operator_task","state":"open","priority":1,
             "updated_at":ago(90_000),"evidence":[{"at":ago(60)}]},
            {"key":"p:AFTER","kind":"lane","state":"open","priority":9,
             "depends_on":["p:PROVEN"],"updated_at":ago(10)}
        ],"activity":[]}),
    );
    show(&mut probe, "p:STEP", 90_000);
    let observation = run(&probe);
    assert!(observation.complete, "{:?}", observation.blind);
    let subjects: BTreeSet<_> = observation
        .signals
        .iter()
        .map(|signal| signal.subject.as_str())
        .collect();
    assert_eq!(
        subjects,
        BTreeSet::from([
            "stall_no_event:p:A",
            "question_overdue:p:Q:1",
            "question_overdue:p:Q:2",
            "inbox_overdue:p:OLD",
            "operator_step_untested:p:STEP",
            "operator_step_no_guard:p:STEP",
            "operator_step_stale:p:STEP",
        ])
    );
    let first: Vec<_> = observation.signals[..3]
        .iter()
        .map(|signal| signal.subject.as_str())
        .collect();
    assert_eq!(
        first,
        [
            "stall_no_event:p:A",
            "question_overdue:p:Q:1",
            "question_overdue:p:Q:2"
        ]
    );
}

/// A view that cannot be read leaves the check blind and incomplete.
#[test]
fn an_unreadable_view_is_named() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    probe.http.remove(QUESTIONS);
    probe.http.insert(
        "v1/alarms".into(),
        br#"{"alarms":[],"error":"alarms unreadable"}"#.to_vec(),
    );
    let observation = run(&probe);
    assert!(!observation.complete);
    assert_eq!(
        observation.blind.as_deref(),
        Some("not read: alarms, questions")
    );
    let reads = &observation.data["not_checked"]["reads"];
    assert_eq!(reads[0], "alarms: keeper answered with an error");
}

/// A stopped projector, a high burn index, idle gate work and a quiet lane are each reported.
#[test]
fn scheduled_rules_of_the_retired_check_are_kept() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    let mut serve = |path: &str, body: Value| {
        probe
            .http
            .insert(path.into(), body.to_string().into_bytes());
    };
    serve(
        WATERMARK,
        json!({"global":{"updated_at":ago(1801),"age_s":1801}}),
    );
    serve(
        "v1/metrics?day=2027-01-15&metric=claude_burn_index",
        json!({"rows":[{"value":1.5}]}),
    );
    serve(
        SNAPSHOT,
        json!({"items":[
            {"key":"p:DONE","state":"done"},
            {"key":"p:NEXT","state":"open","depends_on":["p:DONE"],"updated_at":ago(7201)},
            {"key":"p:BUSY","state":"open","depends_on":["p:DONE"],"updated_at":ago(7201)},
            {"key":"p:MID","state":"done","depends_on":["p:NEXT"]},
            {"key":"p:GATE","kind":"gate","state":"open","depends_on":["p:MID","p:BUSY"],
             "updated_at":ago(10)}
        ],"activity":[{"key":"p:BUSY","ts":ago(60)}]}),
    );
    probe.commands.insert(
        LANES.into(),
        (
            0,
            format!(
                "refs/remotes/origin/lane/p-next {}\nrefs/remotes/origin/lane/p-busy {0}\n",
                NOW - 90_000
            ),
        ),
    );
    for lane in ["p-next", "p-busy"] {
        let query = format!(
            "git -C /fixture/code/plangraph rev-list --count origin/main..origin/lane/{lane}"
        );
        probe.commands.insert(query, (0, "2\n".into()));
    }
    show(&mut probe, "p:NEXT", 90_000);
    let observation = run(&probe);
    assert!(observation.complete, "{:?}", observation.blind);
    let subjects: BTreeSet<_> = observation
        .signals
        .iter()
        .map(|signal| signal.subject.as_str())
        .collect();
    assert_eq!(
        subjects,
        BTreeSet::from([
            "watermark_stale:global",
            "burn_over:2027-01-15",
            "critical_idle:p:NEXT",
            "lane_idle:p:NEXT",
        ])
    );
}

/// A run the snapshot feed omits silences the idle claim; an unreadable item or question
/// view makes none, and a lane that cannot be counted hides no other.
#[test]
fn an_item_is_called_idle_only_when_the_keeper_confirms_it() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    probe.http.insert(
        SNAPSHOT.into(),
        json!({"items":[
            {"key":"p:RAN","state":"open","updated_at":ago(90_000)},
            {"key":"p:DARK","state":"open","updated_at":ago(90_000)},
            {"key":"p:STILL","state":"open","updated_at":ago(90_000)},
            {"key":"p:GATE","kind":"gate","state":"open","updated_at":ago(10),
             "depends_on":["p:RAN","p:DARK","p:STILL"]}
        ],"activity":[]})
        .to_string()
        .into_bytes(),
    );
    show(&mut probe, "p:RAN", 60);
    show(&mut probe, "p:STILL", 90_000);
    let refs = format!(
        "refs/remotes/origin/lane/gone {}\nrefs/remotes/origin/lane/left {0}\n",
        NOW - 90_000
    );
    probe.commands.insert(LANES.into(), (0, refs));
    probe.commands.insert(
        "git -C /fixture/code/plangraph rev-list --count origin/main..origin/lane/left".into(),
        (0, "1\n".into()),
    );
    let subjects = |observation: &Observation| -> BTreeSet<String> {
        let signals = observation.signals.iter();
        signals.map(|signal| signal.subject.clone()).collect()
    };
    let observation = run(&probe);
    assert!(!observation.complete);
    assert_eq!(
        subjects(&observation),
        BTreeSet::from(["critical_idle:p:STILL".into(), "lane_idle:lane:left".into()])
    );
    let line = "1 item not checked; 1 lane skipped";
    assert_eq!(observation.blind.as_deref(), Some(line));
    let items = &observation.data["not_checked"]["items"];
    assert_eq!(items[0], "p:DARK (HTTP request has no fixture)");
    // Without the questions no item is idle; a lane that names no item needs none.
    probe.http.remove(QUESTIONS);
    let observation = run(&probe);
    assert_eq!(
        subjects(&observation),
        BTreeSet::from(["lane_idle:lane:left".into()])
    );
    let line = "3 items not checked; not read: questions; 1 lane skipped";
    assert_eq!(observation.blind.as_deref(), Some(line));
    let items = &observation.data["not_checked"]["items"];
    let unread =
        ["p:DARK", "p:RAN", "p:STILL"].map(|key| format!("{key} (open questions not read)"));
    assert_eq!(*items, json!(unread));
}

/// An answer without a readable newest event counts as not read.
#[test]
fn an_item_view_without_a_time_is_not_read() {
    for body in [json!({}), json!({"last_activity":{"at":"yesterday"}})] {
        let mut probe = FakeProbe::default();
        quiet(&mut probe);
        probe.http.insert(SNAPSHOT.into(), idle_gate());
        probe
            .http
            .insert(view("p:GATE"), body.to_string().into_bytes());
        let observation = run(&probe);
        assert!(observation.signals.is_empty(), "{body}");
        assert_eq!(observation.blind.as_deref(), Some("1 item not checked"));
        assert_eq!(
            observation.data["not_checked"]["items"],
            json!(["p:GATE (no readable last_activity)"])
        );
    }
}

/// The stored alarm stands in while the watermark is unread and yields to a fresh reading.
#[test]
fn a_stored_watermark_alarm_is_dropped_only_by_a_fresh_reading() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    let stored = json!({"alarms":[
        {"kind":"watermark_stale","key":"","detail":"stored","workflow_id":""}
    ]});
    probe
        .http
        .insert(ALARMS.into(), stored.to_string().into_bytes());
    let subjects = |probe: &FakeProbe| {
        let signals = run(probe).signals.into_iter();
        signals.map(|signal| signal.subject).collect::<Vec<_>>()
    };
    assert!(subjects(&probe).is_empty());
    let stale = json!({"global":{"updated_at":ago(1801),"age_s":1801}});
    probe
        .http
        .insert(WATERMARK.into(), stale.to_string().into_bytes());
    assert_eq!(subjects(&probe), ["watermark_stale:global"]);
    probe.http.remove(WATERMARK);
    assert_eq!(subjects(&probe), ["watermark_stale:global"]);
}

/// One idle gate with nothing to wait for.
fn idle_gate() -> Vec<u8> {
    let items = json!([{"key":"p:GATE","kind":"gate","state":"open","updated_at":ago(90_000)}]);
    let body = json!({"items":items,"activity":[]});
    body.to_string().into_bytes()
}

/// The path of one item view.
fn view(key: &str) -> String {
    format!("v1/show?key={key}&fmt=json")
}

#[path = "waiting_limit_tests.rs"]
mod limits;
