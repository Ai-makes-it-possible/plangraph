use super::collect::{collect, notify_transitions, Target};
use super::finding::{Severity, Signal};
use super::inbox::{Reading, Store};

#[test]
fn unreachable_host_is_a_finding() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let targets = [Target {
        id: "fixture".into(),
        route: Some("fixture".into()),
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
    let targets = [Target {
        id: "fixture".into(),
        route: Some("fixture".into()),
    }];
    let body = serde_json::to_string(&findings).unwrap();
    collect(&local, "overseer", 1, &targets, |_, _| {
        Ok(format!("RUNNER OK fixture 0s\n{body}"))
    })
    .unwrap();
    let target = super::collect::cached_target(&local, "overseer", id, &targets)
        .unwrap()
        .unwrap();
    assert_eq!(target.id, "fixture");
}
