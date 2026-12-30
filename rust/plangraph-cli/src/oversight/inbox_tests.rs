use super::clock::{timestamp, Clock, FakeClock};
use super::collect::{cached_target, collect, Target};
use super::config::{Config, RUNNER_PERIOD};
use super::finding::{Finding, Severity, Signal, State};
use super::inbox::{read_json, write_json, Inbox, Reading, Store, FLOOD_LIMIT};
use serde_json::{json, Value};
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

fn cause_finding(host: &str, key: &str, at: i64, count: u64, to: &[&str]) -> Finding {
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

fn store_finding(root: &Path, row: &Finding) {
    for role in &row.to {
        let dir = root.join("inbox").join(role);
        let dir = match row.cleared_at {
            Some(at) => dir.join("cleared").join(at.format("%Y-%m").to_string()),
            None => dir.join("open"),
        };
        write_json(&dir.join(format!("{}.json", row.id)), row).unwrap();
    }
}

const OWNER: &str = r#"
owner_role = "routing"
owner_item = "fixture:FIX-CHECK"
"#;

fn fixture_config(check: &str, period: i64, ownership: &str) -> Result<Config, String> {
    Config::parse(&format!(
        r#"
[[check]]
id = "{check}"
signal = "fixture"
algorithm = "threshold"
period = {period}
hosts = ["all"]
dedup = "{check}:<host>:<subject>"
to = ["overseer", "orchestrator"]
limit = 2
{ownership}
"#
    ))
}

#[test]
fn open_inbox_groups_cause_copies_and_reports_ownership() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join(".local/state/plangraph/oversight");
    let mut old = cause_finding("fixture-a", "shared", 100, 2, &["overseer", "orchestrator"]);
    let mut newest = cause_finding("fixture-a", "shared", 200, 3, &["overseer"]);
    old.last_seen = newest.last_seen;
    newest.evidence = json!({"item": "fixture:FIX-CAUSE"});
    let other_key = cause_finding("fixture-a", "other", 200, 10, &["overseer"]);
    let other_host = cause_finding("fixture-b", "shared", 300, 11, &["overseer"]);
    let mut cleared = cause_finding("fixture-a", "shared", 250, 7, &["overseer"]);
    cleared.state = State::Cleared;
    cleared.cleared_at = Some(timestamp(275));
    for row in [&old, &newest, &other_key, &other_host, &cleared] {
        store_finding(&root, row);
    }

    let lines = super::open_inbox(home.path(), 400).unwrap();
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

    // The freshest constituent comes only from the remote host, which also returns a copy
    // of the older constituent. Preserve both raw IDs for acknowledgement routing.
    let local = Store::new(&home.path().join("local"));
    for row in [&old, &other_key, &other_host] {
        store_finding(&local.root, row);
    }
    let remote = Store::new(&home.path().join("remote"));
    for row in [&old, &newest] {
        store_finding(&remote.root, row);
    }
    let targets = [Target {
        id: "fixture-a".into(),
        aliases: Vec::new(),
        route: None,
        wsl: None,
    }];
    let fetch = |_: &Target, role: &str| {
        let remote = remote.read()?;
        let raw = serde_json::to_string(&remote.list(role, 400)).unwrap();
        Ok(format!("RUNNER OK fixture-a 0s\n{raw}"))
    };
    let reports = collect(&local, "overseer", 400, &targets, fetch).unwrap();
    let inbox = local.read().unwrap();
    let rows = super::inbox_rows(&inbox, &reports, "overseer", 400);
    let raw: Vec<Finding> = serde_json::from_str(&serde_json::to_string(&rows).unwrap()).unwrap();
    assert_eq!(raw.len(), 5);
    let lines = super::inbox_text(rows, &config, 400, true, false);
    assert_eq!(lines.len(), 3, "{lines:#?}");
    let line = lines.iter().find(|line| line.contains(&newest.id)).unwrap();
    assert!(
        line.contains("count=5") && line.contains("owner=routing item=fixture:FIX-CAUSE"),
        "{line}"
    );
    let id = line.split_whitespace().nth(2).unwrap();
    assert_eq!(id, newest.id);
    let target = cached_target(&local, "overseer", id, &targets)
        .unwrap()
        .unwrap();
    assert_eq!(target.id, "fixture-a");

    super::command(
        home.path(),
        &Default::default(),
        &[
            "ack".into(),
            id.into(),
            "--item".into(),
            "fixture:ACK".into(),
        ],
        &FakeClock(400),
    )
    .unwrap();
    let persisted = Store::new(&root).read().unwrap();
    let rows = persisted.list("overseer", 400);
    assert_eq!(rows.iter().filter(|row| row.ack.is_some()).count(), 1);
    assert_eq!(rows.iter().find(|row| row.ack.is_some()).unwrap().id, id);
    let actionable = super::inbox_text(rows, &config, 400, true, true);
    let line = actionable
        .iter()
        .find(|line| line.contains(&old.id))
        .unwrap();
    assert!(line.contains("count=2") && !line.contains(id), "{line}");

    let rows = super::inbox_rows(&inbox, &reports, "orchestrator", 400);
    let lines = super::inbox_text(rows, &config, 400, true, false);
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(lines[0].contains("owner=routing item=fixture:FIX-CHECK"));
}

#[test]
fn only_covered_unowned_red_checks_are_deletion_candidates() {
    use super::probe_fake::FakeProbe;
    use super::runner::{run_checks, Runtime};
    use std::sync::Arc;
    use std::time::Duration;

    let home = tempfile::tempdir().unwrap();
    let store = Store::new(home.path());
    let check = "keeper.health";
    let period = 3600;
    let run = |config, now, body: Option<&str>, forced| {
        let mut probe = FakeProbe::default();
        if let Some(body) = body {
            probe
                .http
                .insert("v1/health".into(), body.as_bytes().into());
        }
        let runtime = Arc::new(Runtime {
            config,
            env: Default::default(),
            home: home.path().into(),
            host: "fixture".into(),
            roles: ["keeper".into()].into(),
            probe: Arc::new(probe),
        });
        let report = run_checks(
            &FakeClock(now),
            runtime,
            &store,
            forced,
            Duration::from_secs(1),
        )
        .unwrap();
        serde_json::to_value(report).unwrap()
    };
    let run_unowned = |now, body, forced| {
        run(
            fixture_config(check, period, "").unwrap(),
            now,
            body,
            forced,
        )
    };
    let red = Some(r#"{"status":"failed"}"#);
    let beat = period + RUNNER_PERIOD;
    let start = 1000;
    let checkpoint = store.root.join("state/keeper.health.json");
    let coverage = || read_json::<Value>(&checkpoint).unwrap().unwrap()["red_coverage"].clone();
    for hour in 0..24 {
        let report = run_unowned(start + hour * beat, red, None);
        assert_eq!(report["checked"], 1);
        assert!(report["deletion_candidates"].is_null());
        assert_eq!(coverage()["covered_seconds"], hour * period);
    }
    let threshold = start + 24 * beat;
    let report = run_unowned(threshold, red, None);
    let candidate = json!([{"check": check, "last_red": threshold, "covered_seconds": 86_400}]);
    assert_eq!(report["deletion_candidates"], candidate);
    let ledger = fs::read_to_string(store.root.join("runs.jsonl")).unwrap();
    let last: Value = serde_json::from_str(ledger.lines().last().unwrap()).unwrap();
    assert_eq!(last["deletion_candidates"], candidate);

    let owned = run(
        fixture_config(check, period, OWNER).unwrap(),
        threshold + 1,
        red,
        None,
    );
    assert_eq!(owned["checked"], 0);
    assert!(owned["deletion_candidates"].is_null());
    let mut stopped_config = fixture_config(check, period, "").unwrap();
    stopped_config.check.clear();
    assert!(run(stopped_config, threshold + 2, red, None)["deletion_candidates"].is_null());

    let forced = run_unowned(threshold + period, red, Some(check));
    assert!(forced["deletion_candidates"].is_null());
    assert_eq!(coverage()["last_red"], threshold);
    assert_eq!(
        run_unowned(threshold + beat, red, None)["deletion_candidates"],
        candidate
    );
    assert!(run_unowned(threshold + beat + 1, red, None)["deletion_candidates"].is_null());
    let late = threshold + 2 * period;
    run_unowned(late, red, None);
    assert_eq!(coverage()["covered_seconds"], 0);

    let mut at = late;
    for result in [
        None,
        Some(r#"{"status":"ok","schema_version":0}"#),
        Some(r#"{"status":"ok"}"#),
    ] {
        at += period;
        run_unowned(at, red, None);
        assert_eq!(coverage()["covered_seconds"], period);
        at += period;
        run_unowned(at, result, None);
        assert!(coverage().is_null());
        at += period;
        run_unowned(at, red, None);
        assert_eq!(coverage()["covered_seconds"], 0);
    }

    run_unowned(at - 1, red, None);
    assert_eq!(coverage()["covered_seconds"], 0);
    run_unowned(at + period, red, None);
    assert_eq!(coverage()["covered_seconds"], period);
    let longer = fixture_config(check, 2 * period, "").unwrap();
    assert_eq!(run(longer, at + period + 1, red, None)["checked"], 0);
    assert!(coverage().is_null());
    let mut legacy = read_json::<Value>(&checkpoint).unwrap().unwrap();
    legacy.as_object_mut().unwrap().remove("red_coverage");
    write_json(&checkpoint, &legacy).unwrap();
    run_unowned(at + 2 * period, red, None);
    assert_eq!(coverage()["covered_seconds"], 0);
    run_unowned(at + 3 * period, red, None);
    assert_eq!(coverage()["covered_seconds"], period);
    run_unowned(at + 4 * period, red, Some(check));
    run_unowned(at + 4 * period - 1, red, None);
    assert_eq!(coverage()["covered_seconds"], 0);
}
