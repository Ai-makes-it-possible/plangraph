use super::*;
use crate::oversight::config::{self, Check};
use crate::oversight::finding::Remind;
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
        assert!(second.signals[0].remind == Some(Remind::Full));
        assert!(second.signals[0].severity == Severity::Urgent);
    }
    let fresh = run(
        &probe(Some("RUNNER OK controller 30s\n[]\n")),
        json!({"controller":{"failures":5}}),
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

/// A reply that names another host, or none the registry knows, is not this keeper's heartbeat.
#[test]
fn a_reply_that_names_another_host_is_not_read() {
    for name in ["builder", "local"] {
        let probe = probe(Some(&format!("RUNNER OK {name} 30s\n[]\n")));
        let second = run(&probe, run(&probe, Value::Null).data);
        let reason = "cannot be read: the reply from controller carries another host's label";
        assert!(second.signals[0].summary.ends_with(reason), "{name}");
    }
    let mut known = probe(Some("RUNNER OK Vault 30s\n[]\n"));
    let path = std::path::Path::new("/fixture/.config/plangraph/hosts.json");
    let bytes = known.read_file(path).unwrap().unwrap();
    let mut registry: Value = serde_json::from_slice(&bytes).unwrap();
    registry["hosts"][1]["aliases"] = json!(["vault"]);
    known.file(path, 2, 0, registry.to_string());
    assert_eq!(run(&known, Value::Null).data["controller"]["failures"], 0);
}

/// The reply is another host's text: the finding says what was wrong and quotes none of it.
#[test]
fn a_bad_reply_is_named_without_its_text() {
    let secret = format!("sk-{}", "a1".repeat(20));
    for (reply, what) in [
        (
            format!("RUNNER OK {secret} 30s\n[]\n"),
            "carries another host's label",
        ),
        (
            format!("RUNNER OK controller {secret}\n[]\n"),
            "has no age number",
        ),
        (
            format!("RUNNER OK controller 30s\n{secret}\n"),
            "has invalid inbox rows",
        ),
        (format!("{secret}\n[]\n"), "has an invalid runner line"),
        ("RUNNER OK 30s\n[]\n".to_owned(), "has no host label"),
    ] {
        let probe = probe(Some(&reply));
        let second = run(&probe, run(&probe, Value::Null).data);
        let summary = &second.signals[0].summary;
        let reason = format!("the reply from controller {what}");
        assert!(summary.ends_with(&reason), "{summary}");
        let finding = format!("{summary} {}", second.signals[0].evidence);
        assert!(!finding.contains(&secret), "{finding}");
    }
}

/// The own host is left out by its canonical id, also when `self` is an alias.
#[test]
fn a_self_alias_is_not_watched() {
    let mut probe = probe(None);
    let path = std::path::Path::new("/fixture/.config/plangraph/hosts.json");
    let bytes = probe.read_file(path).unwrap().unwrap();
    let mut registry: Value = serde_json::from_slice(&bytes).unwrap();
    registry["self"] = json!("Builder Box");
    registry["hosts"][0]["aliases"] = json!(["builder box"]);
    registry["hosts"][0]["env"]["PG_HOST_ROLES"] = json!("keeper");
    probe.file(path, 2, 0, registry.to_string());
    let watched = run(&probe, Value::Null).data;
    let hosts: Vec<_> = watched.as_object().unwrap().keys().collect();
    assert_eq!(hosts, ["controller"]);
}
