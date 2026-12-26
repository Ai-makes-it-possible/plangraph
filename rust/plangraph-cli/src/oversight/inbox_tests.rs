use super::clock::{Clock, FakeClock};
use super::finding::{Severity, Signal};
use super::inbox::{Inbox, Reading, Store, FLOOD_LIMIT};
use std::fs;

fn report(inbox: &mut Inbox, now: i64, firing: bool) {
    let signals = if firing {
        vec![Signal::new("log", Severity::Warn, "feeder refused")]
    } else {
        vec![]
    };
    inbox.observe(&reading("feeder.error", now, &["overseer".into()]), signals);
}

fn reading<'a>(check: &'a str, now: i64, to: &'a [String]) -> Reading<'a> {
    Reading {
        host: "fixture",
        check,
        dedup: "<check>:<host>:<normalized reason>",
        to,
        now,
        period: 120,
        clear_after: 3,
        probe: None,
    }
}

#[test]
fn finding_lifecycle_preserves_identity_and_raises_severity_on_repeat() {
    let mut inbox = Inbox::default();
    let mut clock = FakeClock(1);
    let steps = [
        (0, true, true, Severity::Warn),
        (30, true, true, Severity::Warn),
        (60, false, true, Severity::Warn),
        (90, false, true, Severity::Warn),
        (120, false, false, Severity::Warn),
        (120 + 2 * 86_400, true, true, Severity::Urgent),
    ];
    let mut id = None;
    for (time, firing, open, severity) in steps {
        clock.0 = 1 + time;
        report(&mut inbox, clock.now(), firing);
        let rows = inbox.list("overseer", time);
        assert_eq!(rows.len(), 1);
        let row = rows[0];
        assert_eq!(row.is_open(), open);
        assert_eq!(row.severity, severity);
        assert_eq!(id.get_or_insert(row.id.clone()), &row.id);
    }
    let id = id.unwrap();
    inbox
        .ack(
            &id,
            "overseer",
            clock.now(),
            Some("FIX-1"),
            Some("LE-1"),
            None,
        )
        .unwrap();
    let row = inbox.list("overseer", clock.now())[0];
    assert_eq!(row.ack.as_ref().unwrap().item, "FIX-1");
    assert_eq!(row.ack.as_ref().unwrap().lesson.as_deref(), Some("LE-1"));
}

#[test]
fn cleared_without_ack_is_listed_first() {
    let mut inbox = Inbox::default();
    report(&mut inbox, 1, true);
    for now in 2..=4 {
        report(&mut inbox, now, false);
    }
    inbox.observe(
        &reading("units.failed", 5, &["overseer".into()]),
        vec![Signal::new("timer", Severity::Urgent, "failed")],
    );
    let rows = inbox.list("overseer", 86_405);
    assert_eq!(rows[0].status(), "CLEARED-UNACKED");
    assert_eq!(rows[1].status(), "OPEN");
    assert!(inbox.list("attended-impl", 86_405).is_empty());
}

#[test]
fn flood_guard_does_not_consume_signals_that_could_not_be_recorded() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path());
    let signals = || {
        (0..FLOOD_LIMIT + 1)
            .map(|n| Signal::new(&format!("timer-{n:02}"), Severity::Warn, "failed"))
            .collect()
    };
    let to = ["overseer".into()];
    assert_eq!(
        store
            .edit(|inbox| Ok(inbox
                .observe(&reading("units.failed", 1, &to), signals())
                .dropped))
            .unwrap(),
        1
    );
    assert_eq!(store.read().unwrap().list("overseer", 1).len(), FLOOD_LIMIT);
    assert_eq!(
        store
            .edit(|inbox| Ok(inbox
                .observe(&reading("units.failed", 2, &to), signals())
                .dropped))
            .unwrap(),
        0
    );
    assert_eq!(
        store.read().unwrap().list("overseer", 2).len(),
        FLOOD_LIMIT + 1
    );
}

#[test]
fn interrupted_candidate_is_ignored_and_existing_inbox_remains_whole() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path());
    store
        .edit(|inbox| {
            report(inbox, 1, true);
            Ok(())
        })
        .unwrap();

    // A killed atomic writer can leave only its same-directory candidate. Readers open the
    // canonical path and therefore never see a partially serialized candidate.
    let open = root.path().join("inbox/overseer/open");
    fs::write(open.join(".tmp-interrupted"), b"{\"findings\":").unwrap();
    let inbox = store.read().unwrap();
    assert_eq!(inbox.list("overseer", 1).len(), 1);
    assert!(inbox.list("overseer", 1)[0].is_open());
}

/// A reason-based feeder observation can raise multiple independent findings.
#[test]
fn beta_regression_feeder_reason_keys() {
    let mut inbox = Inbox::default();
    let recipients = ["overseer".into()];
    let reading = Reading {
        dedup: "feeder.refusal:<host>:<reason>",
        ..reading("feeder.refusal", 5, &recipients)
    };
    inbox.observe(
        &reading,
        ["keeper unavailable", "quota unavailable"]
            .map(|reason| Signal::new(reason, Severity::Warn, reason))
            .into(),
    );
    let rows = inbox.list("overseer", 5);
    assert_eq!(rows.len(), 2);
    for reason in ["keeper unavailable", "quota unavailable"] {
        assert!(rows.iter().any(|row| row.key.ends_with(reason)));
    }
}

/// Every distinct profile drift survives inbox deduplication across observations.
#[test]
fn profile_drift_keeps_distinct_messages() {
    let home = tempfile::tempdir().unwrap();
    let rows = vec![
        "profile drift in writer limit".into(),
        "profile drift in runner limit".into(),
    ];
    super::host_profile_observation(home.path(), "fixture", rows.clone()).unwrap();
    super::host_profile_observation(home.path(), "fixture", rows).unwrap();
    let store = super::inbox::Store::new(&home.path().join(".local/state/plangraph/oversight"));
    let inbox = store.read().unwrap();
    let findings = inbox.list("overseer", chrono::Utc::now().timestamp());
    assert_eq!(findings.len(), 2);
    assert_ne!(findings[0].id, findings[1].id);
}

/// A scheduled check upgrades stored release rows and finishes removing old copies.
#[test]
fn scheduled_pass_upgrades_stored_inbox_rows() {
    use super::{
        config::{Config, BUILTIN},
        probe_fake::FakeProbe,
        runner::{run_checks, Runtime},
    };
    use std::{collections::BTreeSet, sync::Arc, time::Duration};
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    store
        .edit(|inbox| {
            for (check, probe, subject) in [
                ("checks.always-failing", None, "old-schedule"),
                ("oversight.blind", Some("alpha.intake"), "old-blind"),
                ("landing.train-age", None, "old-retired"),
                ("live-page.alarm-command", None, "old-external"),
            ] {
                let reading = Reading {
                    check,
                    probe,
                    host: "fixture",
                    to: &["attended-impl".into()],
                    dedup: "<check>:<host>:<subject>",
                    now: 9990,
                    period: 0,
                    clear_after: 1,
                };
                let changes = inbox.observe_with_coverage(
                    &reading,
                    vec![Signal::new(subject, Severity::Urgent, subject)],
                    true,
                );
                inbox.owe(&changes.urgent);
            }
            Ok(())
        })
        .unwrap();
    let old = state.path().join("inbox/attended-impl/open");
    let copies: Vec<_> = std::fs::read_dir(&old)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let bytes = std::fs::read(&path).unwrap();
            (path, bytes)
        })
        .collect();
    let runtime = Arc::new(Runtime {
        config: Config::parse(BUILTIN).unwrap(),
        env: Default::default(),
        home: state.path().into(),
        host: "fixture".into(),
        roles: BTreeSet::new(),
        probe: Arc::new(FakeProbe::default()),
    });
    let run = |id| {
        run_checks(
            &FakeClock(10_000),
            Arc::clone(&runtime),
            &store,
            Some(id),
            Duration::from_secs(1),
        )
    };
    assert_eq!(
        run("alpha.intake").err().as_deref(),
        Some("unknown scheduled check alpha.intake")
    );
    run("oversight.stale").unwrap();
    assert_eq!(std::fs::read_dir(&old).unwrap().count(), 0);
    let rows = store.read().unwrap();
    for row in rows
        .list("overseer", 10_000)
        .into_iter()
        .chain(rows.list("attended-impl", 10_000))
        .filter(|row| row.summary.starts_with("old-"))
    {
        match row.summary.as_str() {
            "old-blind" | "old-retired" => assert!(!row.is_open() && !row.still_due()),
            _ => assert!(row.is_open() && row.to == ["overseer"] && row.still_due()),
        }
    }
    assert_eq!(
        rows.list("overseer", 10_000)
            .into_iter()
            .chain(rows.list("attended-impl", 10_000))
            .filter(|row| row.summary.starts_with("old-"))
            .count(),
        4
    );
    for (path, bytes) in copies {
        std::fs::write(path, bytes).unwrap();
    }
    run("oversight.stale").unwrap();
    assert_eq!(std::fs::read_dir(&old).unwrap().count(), 0);
}
