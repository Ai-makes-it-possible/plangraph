//! `landing.queue`: one alarm for an unreadable source or a silent tick, cleared by itself.
use super::{land_queue::ID, *};
use crate::oversight::{
    config::{Config, BUILTIN},
    probe_fake::FakeProbe,
};

/// Read the configured mode even when the other mode has a healthy record.
fn observe(mode: &str, record: Option<&str>, now: i64, files: &[(&str, &str)]) -> Observation {
    let home = tempfile::tempdir().unwrap();
    let dir = crate::land_queue::state::dir(home.path());
    std::fs::create_dir_all(&dir).unwrap();
    for (source, path) in [("act", "last.json"), ("shadow", "shadow.jsonl")] {
        let healthy = json!({"mode":source,"at":now,"unreadable":[]}).to_string();
        if let Some(contents) = if source == mode {
            record
        } else {
            Some(healthy.as_str())
        } {
            let suffix = if source == "shadow" {
                "\n{\"mode\":\"preview\"}\n"
            } else {
                ""
            };
            std::fs::write(dir.join(path), format!("{contents}{suffix}")).unwrap();
        }
    }
    let config = Config::parse(BUILTIN).unwrap();
    let mut probe = FakeProbe::default();
    for (file, mode) in files {
        probe.file(
            home.path().join(".config/plangraph").join(file),
            1,
            now,
            format!("PG_LAND_QUEUE_MODE={mode}\n"),
        );
    }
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
    for mode in ["act", "shadow"] {
        let files = [("land-queue.env", mode)];
        let good = json!({"at":1000,"mode":mode,"unreadable":[]}).to_string();
        let blind =
            json!({"at":1000,"mode":mode,"unreadable":["merge-queue","keeper-items"]}).to_string();
        let cleared = observe(mode, Some(&good), 1600, &files);
        assert!(cleared.signals.is_empty() && cleared.complete, "{mode}");

        for (record, now, expected) in [
            (
                Some(blind.as_str()),
                1000,
                "cannot read merge-queue, keeper-items",
            ),
            (Some(good.as_str()), 1601, "last ran 601s ago"),
            (Some("{"), 1000, "no readable record"),
            (None, 1000, "no readable record"),
        ] {
            let observed = observe(mode, record, now, &files);
            assert_eq!(observed.signals.len(), 1, "{mode}: {expected}");
            assert!(
                observed.signals[0].summary.contains(expected),
                "{mode}: {expected}"
            );
            assert_eq!(observed.signals[0].subject, "");
            assert!(observed.complete);
        }
    }
}

/// Select the same observation as the service with either file or an override.
#[test]
fn landing_observation_follows_the_service_environment_file_order() {
    for (files, mode, path) in [
        (&[("render.env", "act")][..], "act", "land-queue/last.json"),
        (
            &[("land-queue.env", "act")][..],
            "act",
            "land-queue/last.json",
        ),
        (
            &[("render.env", "act"), ("land-queue.env", "shadow")][..],
            "shadow",
            "land-queue/shadow.jsonl",
        ),
        (
            &[("render.env", "shadow"), ("land-queue.env", "act")][..],
            "act",
            "land-queue/last.json",
        ),
    ] {
        let observed = observe(mode, None, 1000, files);
        assert_eq!(observed.signals.len(), 1, "{files:?}");
        assert_eq!(observed.signals[0].evidence["file"], path);
    }
}
