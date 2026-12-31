use super::clock::{timestamp, Clock, FakeClock};
use super::collect::{collect, Target};
use super::config::{fixture_config, OWNER};
use super::finding::{Finding, Severity, Signal, State};
use super::inbox::{write_json, Inbox, Reading, Store, FLOOD_LIMIT};
use super::inbox_ack::acknowledge;
use super::inbox_view::{inbox_rows, inbox_text, record_registry_owner, InboxOwnership};
use serde_json::json;
use std::fs;
use std::path::Path;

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
    let findings = inbox.list("attended-impl", chrono::Utc::now().timestamp());
    assert_eq!(findings.len(), 2);
    assert_ne!(findings[0].id, findings[1].id);
}

pub(super) fn cause_finding(host: &str, key: &str, at: i64, count: u64, to: &[&str]) -> Finding {
    let mut signal = Signal::new(key, Severity::Warn, "fixture cause");
    signal.window_count = Some(count);
    Finding::new(
        "checks.always-failing",
        key.into(),
        host,
        &to.iter().map(|role| (*role).into()).collect::<Vec<_>>(),
        at,
        signal,
    )
}

pub(super) fn store_finding(root: &Path, row: &Finding) {
    for role in &row.to {
        let dir = root.join("inbox").join(role);
        let dir = match row.cleared_at {
            Some(at) => dir.join("cleared").join(at.format("%Y-%m").to_string()),
            None => dir.join("open"),
        };
        write_json(&dir.join(format!("{}.json", row.id)), row).unwrap();
    }
}

#[test]
fn open_inbox_groups_cause_copies_and_reports_ownership() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join(".local/state/plangraph/oversight");
    let mut old = cause_finding("fixture-a", "shared", 100, 2, &["overseer", "orchestrator"]);
    let mut newest = cause_finding("fixture-a", "shared", 200, 3, &["overseer"]);
    old.last_seen = newest.last_seen;
    newest.evidence = json!({"item": "fixture:FIX-CAUSE", "current_item": "fixture:FIX-CAUSE"});
    let older_copy = newest.clone();
    newest.touch();
    let other_key = cause_finding("fixture-a", "other", 200, 10, &["overseer"]);
    let other_host = cause_finding("fixture-b", "shared", 300, 11, &["overseer"]);
    let mut cleared = cause_finding("fixture-a", "shared", 250, 7, &["overseer"]);
    cleared.state = State::Cleared;
    cleared.cleared_at = Some(timestamp(275));
    for row in [&old, &newest, &other_key, &other_host, &cleared] {
        store_finding(&root, row);
    }

    let env_path = home.path().join("fixture.env");
    fs::write(&env_path, "PLANGRAPH_HOST_NAME=fixture-a\n").unwrap();
    let lines = super::open_inbox_with_env(home.path(), 400, &env_path, &[]).unwrap();
    assert_eq!(lines.len(), 4, "{lines:#?}");
    let line = lines.iter().find(|line| line.contains(&newest.id)).unwrap();
    assert_eq!(line.split_whitespace().nth(2), Some(newest.id.as_str()));
    assert!(line.contains("count=5"), "{line}");
    assert!(line.contains("first=1970-01-01T00:01:40Z"), "{line}");
    assert!(line.contains("item=fixture:FIX-CAUSE"), "{line}");
    assert!(line.contains(&old.id), "{line}");

    let config = fixture_config(&old.check, 3600, OWNER).unwrap();
    for invalid in [
        r#"owner_role = "routing""#,
        r#"owner_item = "fixture:FIX-CHECK""#,
        &OWNER.replace("routing", "two words"),
        &OWNER.replace("fixture:FIX-CHECK", "FIX-CHECK"),
    ] {
        assert_eq!(
            fixture_config(&old.check, 3600, invalid).unwrap_err(),
            "invalid ownership mapping for check checks.always-failing"
        );
    }

    // The emitter has a newer revision of the displayed ID than the collector.
    let local = Store::new(&home.path().join("local"));
    let local_host = Target {
        id: "fixture-b".into(),
        aliases: Vec::new(),
        route: None,
        wsl: None,
    };
    for row in [&old, &older_copy, &other_key, &other_host] {
        store_finding(&local.root, row);
    }
    let remote = Store::new(&home.path().join("remote"));
    let retired = cause_finding("fixture-retired", "retired", 320, 7, &["overseer"]);
    for row in [&old, &newest, &retired] {
        store_finding(&remote.root, row);
    }
    let targets = || {
        [Target {
            id: "fixture-a".into(),
            aliases: Vec::new(),
            route: None,
            wsl: None,
        }]
    };
    let remote_config = fixture_config(
        &old.check,
        3600,
        &OWNER
            .replace("routing", "orchestrator")
            .replace("FIX-CHECK", "REMOTE-CHECK"),
    )
    .unwrap();
    let fetch = |_: &Target, role: &str| {
        let remote = remote.read()?;
        let rows: Vec<_> = remote
            .list(role, 400)
            .into_iter()
            .cloned()
            .map(|mut row| {
                record_registry_owner(&mut row, Some(&remote_config));
                row
            })
            .collect();
        let raw = serde_json::to_string(&rows).unwrap();
        Ok(format!("RUNNER OK fixture-a 0s\n{raw}"))
    };
    let reports = collect(&local, "overseer", 400, &targets(), fetch).unwrap();
    let inbox = local.read().unwrap();
    let rows = inbox_rows(&inbox, &reports, "overseer", 400);
    let raw: Vec<Finding> = serde_json::from_str(&serde_json::to_string(&rows).unwrap()).unwrap();
    assert_eq!(raw.len(), 7);
    let ownership = InboxOwnership::new(Some(&config), &local_host, &targets(), &reports);
    let lines = inbox_text(rows, &ownership, 400, true, false);
    assert_eq!(lines.len(), 4, "{lines:#?}");
    assert!(lines.iter().any(|line| {
        line.contains(&retired.id) && line.contains("owner=unavailable item=unavailable")
    }));
    let line = lines.iter().find(|line| line.contains(&newest.id)).unwrap();
    assert!(
        line.contains("count=5") && line.contains("owner=unavailable item=fixture:FIX-CAUSE"),
        "{line}"
    );
    let id = line.split_whitespace().nth(2).unwrap();
    assert_eq!(id, newest.id);
    let other = lines
        .iter()
        .find(|line| line.contains(&other_host.id))
        .unwrap();
    assert!(
        other.contains("owner=routing item=fixture:FIX-CHECK"),
        "{other}"
    );

    super::inbox_ack::inspection::save(&local, "overseer", [(&targets()[0], &newest)].into_iter())
        .unwrap();
    let opening = super::inbox_ack::Opening::from(&newest).to_string();
    acknowledge(
        &local,
        (&local_host, 400),
        id,
        &[
            ("--item", "fixture:ACK"),
            ("--host", "fixture-a"),
            ("--opening", opening.as_str()),
        ]
        .into(),
        || Ok(Vec::from(targets())),
        |_, _| panic!("the collector already cached the exact constituent"),
        |target, role, id, opening, flags| {
            assert_eq!(target.id, "fixture-a");
            assert_eq!(opening, super::inbox_ack::Opening::from(&newest));
            remote.edit(|inbox| inbox.ack(id, role, 400, flags.get("--item").copied(), None, None))
        },
    )
    .unwrap();
    let persisted = remote.read().unwrap();
    let rows = persisted.list("overseer", 400);
    assert_eq!(rows.iter().filter(|row| row.ack.is_some()).count(), 1);
    assert_eq!(rows.iter().find(|row| row.ack.is_some()).unwrap().id, id);
    assert!(local
        .read()
        .unwrap()
        .list("overseer", 400)
        .iter()
        .all(|row| row.ack.is_none()));
    let reports = collect(&local, "overseer", 400, &targets(), fetch).unwrap();
    let inbox = local.read().unwrap();
    let ownership = InboxOwnership::new(Some(&config), &local_host, &targets(), &reports);
    let rows = inbox_rows(&inbox, &reports, "overseer", 400);
    let actionable = inbox_text(rows, &ownership, 400, true, true);
    let line = actionable
        .iter()
        .find(|line| line.contains(&old.id))
        .unwrap();
    assert!(line.contains("count=2") && !line.contains(id), "{line}");
    assert!(line.contains("item=fixture:FIX-CAUSE"), "{line}");

    let rows = inbox_rows(&inbox, &reports, "orchestrator", 400);
    let lines = inbox_text(rows, &ownership, 400, true, false);
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(lines[0].contains("owner=orchestrator item=fixture:REMOTE-CHECK"));
}

/// Registry failures leave stored findings visible in both human views.
#[test]
fn inbox_and_digest_keep_findings_when_ownership_registry_is_unreadable() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join(".local/state/plangraph/oversight");
    let row = cause_finding("fixture", "signal", 100, 2, &["overseer"]);
    store_finding(&root, &row);
    let malformed = home.path().join("malformed.toml");
    fs::write(&malformed, "check = [").unwrap();
    for path in [home.path().join("absent.toml"), malformed] {
        let process = (super::CHECKS_ENV.into(), path.to_str().unwrap().into());
        let lines = super::open_inbox_with_env(
            home.path(),
            400,
            &home.path().join("absent.env"),
            std::slice::from_ref(&process),
        )
        .unwrap();
        assert!(lines
            .iter()
            .any(|line| line.contains(&row.id) && line.contains("owner=unavailable")));
        let config = super::load_config(&[process].into()).ok();
        let local_host = Target {
            id: "fixture".into(),
            aliases: Vec::new(),
            route: None,
            wsl: None,
        };
        let ownership = InboxOwnership::new(config.as_ref(), &local_host, &[], &[]);
        let text = inbox_text(vec![&row], &ownership, 400, true, false);
        assert!(text
            .iter()
            .any(|line| line.contains(&row.id) && line.contains("owner=unavailable")));
    }
}
