use super::collect::{collect, notify_transitions, Target};
use super::finding::{Remind, Severity, Signal};
use super::inbox::{Reading, Store};
use super::runner::deliver;
use super::send::bus;
use std::time::{Duration, Instant};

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

fn fire(store: &Store, now: i64, severity: Severity) -> Vec<super::finding::Finding> {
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
            Ok(inbox
                .observe(
                    &reading,
                    vec![Signal::new("log", severity, "feeder refused")],
                )
                .urgent)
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
        let failures = notify_transitions(&urgent, |role, message| {
            assert_eq!(role, "overseer");
            assert!(message.starts_with("URGENT F-"));
            sends += 1;
            Ok(())
        });
        assert!(failures.is_empty());
    }
    assert_eq!(sends, 1);
}

#[test]
fn push_failure_does_not_block_write() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let urgent = fire(&store, 1, Severity::Urgent);
    assert_eq!(
        notify_transitions(&urgent, |_, _| Err("unavailable".into())).len(),
        1
    );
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
    let target = super::collect::cached_target(&local, "overseer", id, &targets)
        .unwrap()
        .unwrap();
    assert_eq!(target.id, "fixture");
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
    let body = serde_json::to_string(&fire(&remote, 1, Severity::Urgent)).unwrap();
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
    let found = super::collect::fresh_target(
        &targets,
        "overseer",
        &rows[1].findings[0].id,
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
    assert_eq!(found.id, "broken-write");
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

/// A line without a numeric receipt is not delivered, a recipient that hangs takes no time from
/// the others, and with nothing left of the run nothing is sent.
#[cfg(unix)]
#[test]
fn each_recipient_has_its_own_time_and_only_a_receipt_counts() {
    use pg_worker_core::executable_test_support::write_private_executable;

    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_private_executable(
        bin.join("fleet-msg"),
        "#!/bin/sh\ncase \"$2\" in\nslow) exec sleep 30 ;;\naway) echo 'queued 1f (will retry)' ;;\n\
         bare) echo 'sent 1f seq=None' ;;\n*) echo 'sent 1f seq=7' ;;\nesac\n",
    );
    let store = Store::new(&home.path().join("state"));
    let mut urgent = fire(&store, 1, Severity::Urgent);
    urgent[0].to = ["slow", "away", "bare", "quick"]
        .map(str::to_owned)
        .to_vec();
    let spool = home.path().join("spool");
    let end = Instant::now() + Duration::from_secs(75);
    let mut send = bus(home.path(), spool.clone(), &urgent, end);
    assert!(send("slow", "line").is_err());
    assert!(send("away", "line").unwrap_err().contains("queued"));
    assert!(send("bare", "line").unwrap_err().contains("queued"));
    assert_eq!(send("quick", "line"), Ok(()));
    let mut late = bus(home.path(), spool, &urgent, Instant::now());
    assert!(late("quick", "line").unwrap_err().contains("no time left"));
}

/// The client drains its spool before it takes a new message: an old one to a stalled recipient
/// in the shared spool keeps no other line out, and a line only queued still reaches that spool.
#[cfg(unix)]
#[test]
fn an_old_message_to_a_stalled_recipient_holds_back_no_other() {
    use pg_worker_core::executable_test_support::write_private_executable;

    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join(".local/bin");
    let shared = home.path().join("spool");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("old.json"), r#"{"to":"a-stalled"}"#).unwrap();
    let script = format!(
        "#!/bin/sh\nspool=\"${{FLEET_MSG_SPOOL:-{shared}}}\"\n\
         if grep -qs a-stalled \"$spool\"/*.json; then exec sleep 30; fi\n\
         if [ \"$2\" = a-stalled ]; then echo '{{\"to\":\"a-stalled\"}}' > \"$spool/new.json\"; exec sleep 30; fi\n\
         echo \"$2\" >> {home}/taken\necho 'sent 1f seq=7'\n",
        shared = shared.display(),
        home = home.path().display()
    );
    write_private_executable(bin.join("fleet-msg"), &script);
    let store = Store::new(&home.path().join("state"));
    let mut urgent = fire(&store, 1, Severity::Urgent);
    urgent[0].to = ["a-stalled", "b-healthy"].map(str::to_owned).to_vec();
    let end = Instant::now() + Duration::from_secs(6);
    let send = bus(home.path(), shared.clone(), &urgent, end);
    deliver(&store, &urgent, send).unwrap();
    let taken = std::fs::read_to_string(home.path().join("taken")).unwrap();
    assert_eq!(taken, "b-healthy\n");
    assert!(shared.join("old.json").exists() && shared.join("new.json").exists());
    assert!(!shared.join("oversight/new.json").exists());
}

/// Each reminder is recorded as soon as its recipient has it, not when the last send is over.
#[test]
fn a_receipt_is_stored_before_the_next_recipient_is_tried() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let urgent = store
        .edit(|inbox| {
            let mut urgent = Vec::new();
            for role in ["a-first", "b-second"] {
                let mut signal = Signal::new(role, Severity::Urgent, "failed");
                signal.remind = Some(Remind::Full);
                let reading = Reading {
                    host: "fixture",
                    check: role,
                    probe: None,
                    dedup: "<check>",
                    to: &[role.to_owned()],
                    now: 1,
                    period: 300,
                    clear_after: 3,
                };
                urgent.extend(inbox.observe(&reading, vec![signal]).urgent);
            }
            Ok(urgent)
        })
        .unwrap();
    let mut seen = Vec::new();
    deliver(&store, &urgent, |role, _| {
        let inbox = store.read().unwrap();
        seen.push((role.to_owned(), inbox.list("a-first", 1)[0].told.is_some()));
        Ok(())
    })
    .unwrap();
    let order = [("a-first", false), ("b-second", true)];
    assert_eq!(seen, order.map(|(role, told)| (role.to_owned(), told)));
}
