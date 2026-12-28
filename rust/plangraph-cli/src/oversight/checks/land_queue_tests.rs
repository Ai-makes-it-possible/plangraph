//! `landing.queue`: one alarm for an unreadable source or a silent tick, cleared by itself.
use super::{land_queue::ID, *};
use crate::oversight::{
    config::{Config, BUILTIN},
    probe_fake::FakeProbe,
};

/// What the check observes `now` with `record` as the last tick.
fn observe(record: Option<&str>, now: i64) -> Observation {
    let home = tempfile::tempdir().unwrap();
    if let Some(record) = record {
        let dir = crate::land_queue::state::dir(home.path());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("last.json"), record).unwrap();
    }
    let dir = crate::land_queue::state::dir(home.path());
    std::fs::create_dir_all(&dir).unwrap();
    let shadow = json!({"at":now,"mode":"shadow","unreadable":[],"pulls":[]});
    crate::land_queue::state::publish(&dir, &shadow, Some(&shadow)).unwrap();
    let config = Config::parse(BUILTIN).unwrap();
    let probe = FakeProbe::default();
    let ctx = Context {
        check: config.check.iter().find(|check| check.id == ID).unwrap(),
        config: &config,
        probe: &probe,
        env: &Default::default(),
        home: home.path(),
        host: "fixture",
        roles: &Default::default(),
        prior: Value::Null,
        now,
        heartbeat_age: None,
    };
    super::evaluate(&ctx).unwrap()
}

#[test]
fn one_alarm_for_an_unreadable_source_or_a_silent_tick() {
    let good = r#"{"at":1000,"mode":"act","unreadable":[],"pulls":[]}"#;
    let blind =
        r#"{"at":1000,"mode":"act","unreadable":["merge-queue","keeper-items"],"pulls":[]}"#;
    let legacy_shadow = r#"{"at":1000,"mode":"shadow","unreadable":[],"pulls":[]}"#;
    let cleared = observe(Some(good), 1600);
    assert!(cleared.signals.is_empty() && cleared.complete);

    for (record, now, expected) in [
        (Some(blind), 1000, "cannot read merge-queue, keeper-items"),
        (Some(good), 1601, "last ran 601s ago"),
        (Some("{"), 1000, "no readable record"),
        (Some(legacy_shadow), 1000, "no readable record"),
        (None, 1000, "no readable record"),
    ] {
        let observed = observe(record, now);
        assert_eq!(observed.signals.len(), 1, "{expected}");
        assert!(observed.signals[0].summary.contains(expected), "{expected}");
        // One subject for every cause, so the inbox keeps one finding and can clear it.
        assert_eq!(observed.signals[0].subject, "");
        assert!(observed.complete);
    }
}
