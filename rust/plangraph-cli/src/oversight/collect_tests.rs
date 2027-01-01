use super::collect::{collect, Target};
use super::finding::{Severity, Signal};
use super::inbox::{Reading, Store};
use super::outbox::deliver;

#[test]
fn unreachable_host_is_a_finding() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let targets = [Target {
        id: "fixture".into(),
        aliases: Vec::new(),
        route: Some("fixture".into()),
        wsl: None,
    }];
    let rows = collect(&store, "overseer", 10_000, &targets, |_, _| {
        Err("offline".into())
    })
    .unwrap();
    assert_eq!(rows[0].line, "RUNNER STALE fixture unknown");
    let inbox = store.read().unwrap();
    let row = inbox.list("overseer", 10_000)[0];
    assert_eq!(row.check, "oversight.stale");
    assert_eq!(row.severity, Severity::Urgent);
}

pub(super) fn fire(store: &Store, now: i64, severity: Severity) -> Vec<super::finding::Finding> {
    store
        .edit(|inbox| {
            let reading = Reading {
                host: "fixture",
                check: "feeder.error",
                probe: None,
                dedup: "feeder.error:<host>:<normalized reason>",
                to: &["overseer".into()],
                now,
                period: 120,
                clear_after: 3,
            };
            let signal = Signal::new("log", severity, "feeder refused");
            let urgent = inbox.observe(&reading, vec![signal]).urgent;
            inbox.owe(&urgent);
            Ok(urgent)
        })
        .unwrap()
}

#[test]
fn push_only_on_transition() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let mut sends = 0;
    for (time, severity) in [
        (1, Severity::Warn),
        (2, Severity::Urgent),
        (3, Severity::Urgent),
    ] {
        let urgent = fire(&store, time, severity);
        let send = |role: &str, message: &str| {
            assert_eq!(role, "overseer");
            assert!(message.starts_with("URGENT F-"));
            sends += 1;
            Ok(())
        };
        let unrecorded = deliver(&store, &urgent, time, send, &mut |_| ());
        assert!(unrecorded.is_empty());
    }
    assert_eq!(sends, 1);
}

#[test]
fn push_failure_does_not_block_write() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let urgent = fire(&store, 1, Severity::Urgent);
    let mut failures = Vec::new();
    let refuse = |_: &str, _: &str| Err("unavailable".into());
    deliver(&store, &urgent, 1, refuse, &mut |line| {
        failures.push(line.to_owned())
    });
    assert_eq!(failures.len(), 1);
    assert_eq!(
        store.read().unwrap().list("overseer", 1)[0].severity,
        Severity::Urgent
    );
}

#[test]
fn cached_remote_finding_retains_the_host_for_acknowledgement() {
    let dir = tempfile::tempdir().unwrap();
    let local = Store::new(&dir.path().join("local"));
    let remote = Store::new(&dir.path().join("remote"));
    let findings = fire(&remote, 1, Severity::Urgent);
    let id = &findings[0].id;
    let targets = [
        Target {
            id: "fixture".into(),
            aliases: Vec::new(),
            route: Some("fixture".into()),
            wsl: None,
        },
        Target {
            id: "broken".into(),
            aliases: Vec::new(),
            route: None,
            wsl: None,
        },
    ];
    let body = serde_json::to_string(&findings).unwrap();
    collect(&local, "overseer", 1, &targets[..1], |_, _| {
        Ok(format!("RUNNER OK fixture 0s\n{body}"))
    })
    .unwrap();
    std::fs::write(local.root.join("collect/overseer/broken.json"), "{").unwrap();
    let target = super::inbox_ack::cached_target(&local, "overseer", id, &targets, |_| true)
        .unwrap()
        .unwrap();
    assert_eq!(target.target.id, "fixture");
}

/// A corrupt or unwritable per-host cache leaves the rest of the collection available.
#[test]
fn one_cache_failure_does_not_abort_collection() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let target = |id: &str| Target {
        id: id.into(),
        aliases: Vec::new(),
        route: None,
        wsl: None,
    };
    let targets = [
        target("broken-read"),
        target("broken-write"),
        target("healthy"),
    ];
    let cache = dir.path().join("collect/overseer");
    let remote = Store::new(&dir.path().join("remote"));
    let mut findings = fire(&remote, 1, Severity::Urgent);
    findings[0].host = "broken-write".into();
    let body = serde_json::to_string(&findings).unwrap();
    std::fs::create_dir_all(cache.join("broken-write.json")).unwrap();
    std::fs::write(cache.join("broken-read.json"), "{").unwrap();
    let rows = collect(&store, "overseer", 1000, &targets, |target, _| {
        if target.id == "broken-read" {
            Err("offline".into())
        } else {
            Ok(format!("RUNNER OK {} 0s\n{body}", target.id))
        }
    })
    .unwrap();
    assert_eq!(
        rows.iter().map(|row| row.line.as_str()).collect::<Vec<_>>(),
        [
            "RUNNER STALE broken-read unknown",
            "RUNNER OK broken-write 0s",
            "RUNNER OK healthy 0s"
        ]
    );
    assert_eq!(rows[1].findings.len(), 1);
    assert_eq!(store.read().unwrap().list("overseer", 1000).len(), 1);
    let found = super::inbox_ack::fresh_target(
        &targets,
        "overseer",
        &rows[1].findings[0].id,
        |_| true,
        |target, _| {
            if target.id == "broken-write" {
                Ok(format!("RUNNER OK broken-write 0s\n{body}"))
            } else {
                Err("offline".into())
            }
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(found.target.id, "broken-write");
}

/// Collection and acknowledgement use the same guest command prefix.
#[test]
fn oversight_hops_through_the_configured_wsl_guest() {
    let target = Target {
        id: "fixture-guest".into(),
        aliases: Vec::new(),
        route: Some("fixture-hop".into()),
        wsl: Some((
            "FixtureDistro".into(),
            Some("/opt/test/bin:/usr/bin".into()),
        )),
    };
    let cmd = super::collect::remote_command(&target).unwrap();
    let argv = cmd
        .get_args()
        .map(|arg| arg.to_str().unwrap())
        .collect::<Vec<_>>();
    assert!(
        argv.ends_with(&[
            "fixture-hop",
            "wsl.exe",
            "--distribution",
            "FixtureDistro",
            "--exec",
            "/usr/bin/env",
            "PATH=/opt/test/bin:/usr/bin",
            "plangraph",
            "oversight"
        ]),
        "{argv:?}"
    );
}

/// Coverage travels in a runner reply even when the remote inbox has no findings.
#[test]
fn healthy_remote_feeder_coverage_does_not_depend_on_findings() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("hosts.json"),
        include_str!("../../../../docs/schemas/examples/hosts.example.json"),
    )
    .unwrap();
    let store = Store::new(&dir.path().join("oversight"));
    let targets = [Target {
        id: "compact".into(),
        aliases: Vec::new(),
        route: None,
        wsl: None,
    }];
    let now = 10_000;
    let recent = serde_json::json!({"latest_at":now-5,"evaluated":1});
    let reports = collect(&store, "overseer", now, &targets, |_, _| {
        Ok(format!(
            "RUNNER OK compact 2s\n[]\nFEEDER-SHADOW {recent}\n"
        ))
    })
    .unwrap();
    assert!(reports[0].findings.is_empty());
    let coverage = super::collect::feeder_coverage(dir.path(), &reports, None, now);
    assert!(
        coverage.contains(&format!("FEEDER-SHADOW compact {recent}")),
        "{coverage:?}"
    );
    assert!(coverage
        .iter()
        .any(|line| line == "FEEDER-SHADOW code missing or stale comparison"));
    let coverage = super::collect::feeder_coverage(dir.path(), &reports, None, now + 1800);
    assert!(coverage
        .iter()
        .any(|line| line == "FEEDER-SHADOW compact missing or stale comparison"));
}

/// The own host is left out of the remote hosts by its canonical id, also when `self` is an alias.
#[test]
fn a_self_alias_is_no_remote_target() {
    let dir = tempfile::tempdir().unwrap();
    let host = |id: &str, aliases: &[&str]| {
        serde_json::json!({
            "id":id,"aliases":aliases,"transport":"ssh","os":"linux","state_dir":"/fixture/state",
            "env":{},"session_mb":1,"roles":["implement"],
            "caps":{"max_runs":1,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1},
            "warmup":{"warmup_s":1,"ramp_mb":{"implement":1}},"repos":{}
        })
    };
    let registry = serde_json::json!({"version":1,"self":"Own Box",
        "hosts":[host("own",&["own box"]),host("other",&[])]});
    std::fs::write(dir.path().join("hosts.json"), registry.to_string()).unwrap();
    let ids: Vec<_> = super::collect::targets(dir.path())
        .unwrap()
        .into_iter()
        .map(|target| target.id)
        .collect();
    assert_eq!(ids, ["other"]);
}
