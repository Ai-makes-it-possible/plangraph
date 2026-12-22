use super::*;
use crate::oversight::config::{self, Check};
use crate::oversight::probe::Probe;
use crate::oversight::probe_fake::FakeProbe;
use serde_json::Value;
use std::collections::BTreeSet;

const QUERY: &str = "ssh -o BatchMode=yes -o ConnectTimeout=5 -- controller ~/.local/bin/plangraph oversight inbox --role runner-watch --json";

/// A worker whose registry names one keeper host.
fn probe(reply: Option<&str>) -> FakeProbe {
    let host = |id: &str, roles: &str| {
        json!({
            "id":id,"aliases":[],"transport":"ssh","os":"linux","state_dir":"/fixture/state",
            "env":{"PG_HOST_ROLES":roles},"session_mb":1,"roles":["implement"],
            "caps":{"max_runs":1,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1},
            "warmup":{"warmup_s":1,"ramp_mb":{"implement":1}},"repos":{}
        })
    };
    let registry = json!({"version":1,"self":"builder",
        "hosts":[host("builder","worker"),host("controller","keeper")]});
    let mut probe = FakeProbe::default();
    probe.file(
        "/fixture/.config/plangraph/hosts.json",
        1,
        0,
        registry.to_string(),
    );
    if let Some(reply) = reply {
        probe.commands.insert(QUERY.into(), (0, reply.into()));
    }
    probe
}

/// Run the check as a worker with the given counters.
fn run(probe: &FakeProbe, prior: Value) -> Observation {
    let roles = BTreeSet::from(["worker".to_owned()]);
    let mut check = Check::test(ID, 300);
    check.limit = 2;
    let ctx = Context {
        check: &check,
        config: &config::Config::parse(config::BUILTIN).unwrap(),
        probe,
        env: &Default::default(),
        home: std::path::Path::new("/fixture"),
        host: "builder",
        roles: &roles,
        prior,
        now: 1000,
        heartbeat_age: None,
    };
    evaluate(&ctx).unwrap()
}

/// A stale or unreadable runner alarms on the second sample and a fresh one clears the count.
#[test]
fn a_dead_keeper_runner_is_reported_from_another_host() {
    for reply in [Some("RUNNER STALE controller 900s\n[]\n"), None] {
        let probe = probe(reply);
        let first = run(&probe, Value::Null);
        assert!(first.signals.is_empty());
        let second = run(&probe, first.data);
        assert_eq!(second.signals.len(), 1);
        assert!(second.signals[0].remind);
        assert!(second.signals[0].severity == Severity::Urgent);
        let third = run(&probe, second.data);
        assert!(!third.signals[0].remind);
    }
    let fresh = run(
        &probe(Some("RUNNER OK controller 30s\n[]\n")),
        json!({"controller":{"failures":5,"reminded":{}}}),
    );
    assert!(fresh.signals.is_empty());
    assert_eq!(fresh.data["controller"]["failures"], 0);
}

/// A keeper without a route is reported like a silent one and aborts no sample.
#[test]
fn a_keeper_without_a_route_is_reported() {
    let mut probe = probe(Some("RUNNER OK controller 30s\n[]\n"));
    let path = std::path::Path::new("/fixture/.config/plangraph/hosts.json");
    let bytes = probe.read_file(path).unwrap().unwrap();
    let mut registry: Value = serde_json::from_slice(&bytes).unwrap();
    let mut island = registry["hosts"][1].clone();
    island["id"] = json!("island");
    island["transport"] = json!("keeper");
    registry["hosts"].as_array_mut().unwrap().push(island);
    probe.file(path, 2, 0, registry.to_string());
    let first = run(&probe, Value::Null);
    let second = run(&probe, first.data);
    let subjects: Vec<_> = second.signals.iter().map(|s| s.subject.as_str()).collect();
    assert_eq!(subjects, ["island"]);
}

/// The alarm goes to the attended session and routing from the hosts that are not the keeper.
#[test]
fn the_watch_runs_off_the_keeper_and_reaches_the_attended_session() {
    let config = config::Config::parse(config::BUILTIN).unwrap();
    let check = config.check.iter().find(|check| check.id == ID).unwrap();
    assert_eq!(check.hosts, ["worker", "wsl"]);
    assert_eq!(check.to, ["attended-impl", "routing"]);
    assert_eq!(check.limit, 2);
}
