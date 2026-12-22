use super::*;
use crate::oversight::config::{self, Check};
use crate::oversight::probe_fake::FakeProbe;

const NOW: i64 = 1_800_000_000;

/// Format a stamp `seconds` before the fixture clock.
fn ago(seconds: i64) -> String {
    DateTime::from_timestamp(NOW - seconds, 0)
        .unwrap()
        .to_rfc3339()
}

/// Run the check over a fixture keeper.
fn run(probe: &FakeProbe) -> Observation {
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
            {"key":"p:Q","deadline":ago(60)},
            {"key":"p:LATER","deadline":ago(-60)}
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
             "updated_at":ago(73 * 3600)}
        ]}),
    );
    let observation = run(&probe);
    assert!(observation.complete);
    let subjects: BTreeSet<_> = observation
        .signals
        .iter()
        .map(|signal| signal.subject.as_str())
        .collect();
    assert_eq!(
        subjects,
        BTreeSet::from([
            "stall_no_event:p:A",
            "question_overdue:p:Q",
            "inbox_overdue:p:OLD",
            "operator_step_untested:p:STEP",
            "operator_step_no_guard:p:STEP",
            "operator_step_stale:p:STEP",
        ])
    );
}

/// A view that cannot be read leaves the check blind and incomplete.
#[test]
fn an_unreadable_view_is_named() {
    let mut probe = FakeProbe::default();
    probe.http.insert(
        "v1/alarms".into(),
        br#"{"alarms":[],"error":"alarms unreadable"}"#.to_vec(),
    );
    let observation = run(&probe);
    assert!(!observation.complete);
    let blind = observation.blind.unwrap();
    assert!(blind.contains("alarms unreadable"), "{blind}");
    assert!(blind.contains("questions:"), "{blind}");
}
