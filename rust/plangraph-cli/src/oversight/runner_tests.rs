use super::clock::FakeClock;
use super::config::{Config, BUILTIN, RUNNER_PERIOD};
use super::finding::{Severity, Signal};
use super::inbox::{Reading, Store};
use super::probe_fake::FakeProbe;
use super::runner::{run_checks, runner_line, Runtime};
use super::send::record_unrecorded;
use std::collections::BTreeSet;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn check_error_becomes_blind_finding_and_exit_0() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    let runtime = Runtime {
        env: Default::default(),
        home: state.path().into(),
        host: "fixture".into(),
        roles: BTreeSet::from(["worker".into()]),
        config: Config::parse(BUILTIN).unwrap(),
        probe: Arc::new(FakeProbe {
            reads_fail: true,
            ..Default::default()
        }),
    };
    let clock = FakeClock(10_000);
    let report = run_checks(
        &clock,
        Arc::new(runtime),
        &store,
        Some("feeder.error"),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(report.checked, 1);
    assert_eq!(report.blind, 1);
    let inbox = store.read().unwrap();
    let row = inbox.list("overseer", 10_000)[0];
    assert_eq!(row.check, "oversight.blind");
    assert_eq!(row.key, "oversight.blind:feeder.error:fixture");
    assert_eq!(row.severity, Severity::Warn);
    assert_eq!(row.evidence["reason"], "signal unreadable");
    assert_eq!(
        runner_line(&store, &clock, "fixture", None),
        "RUNNER OK fixture 0s"
    );
}

#[test]
fn stale_heartbeat_prints_runner_stale_on_empty_inbox() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    let clock = FakeClock(10_000);
    assert!(store.read().unwrap().list("overseer", 10_000).is_empty());
    assert_eq!(
        runner_line(&store, &clock, "fixture", None),
        "RUNNER STALE fixture unknown"
    );
}

/// A stale heartbeat produces one durable finding and three healthy observations clear it.
#[test]
fn stale_finding_checks_prior_heartbeat_then_clears_after_recovery() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    let mut config = Config::parse(BUILTIN).unwrap();
    config.check.retain(|row| row.id == "oversight.stale");
    let runtime = Arc::new(Runtime {
        env: Default::default(),
        home: state.path().into(),
        host: "fixture".into(),
        roles: BTreeSet::new(),
        config,
        probe: Arc::new(FakeProbe::default()),
    });
    let run = |now, forced| {
        run_checks(
            &FakeClock(now),
            Arc::clone(&runtime),
            &store,
            forced,
            Duration::from_secs(1),
        )
        .unwrap()
    };
    let read = |now| {
        store
            .read()
            .unwrap()
            .list("overseer", now)
            .into_iter()
            .find(|row| row.check == "oversight.stale")
            .cloned()
            .unwrap()
    };

    assert_eq!(run(10_000, None).checked, 1);
    let missing = read(10_000);
    assert!(missing.evidence["age_seconds"].is_null());
    assert!(missing.is_open());
    for now in [10_060, 10_120, 10_300] {
        run(now, None);
    }
    assert!(!read(10_300).is_open());

    let clock = FakeClock(10_481);
    assert_eq!(
        runner_line(&store, &clock, "fixture", None),
        "RUNNER STALE fixture 181s"
    );
    assert_eq!(run(clock.0, Some("oversight.stale")).checked, 1);
    assert_eq!(
        runner_line(&store, &clock, "fixture", None),
        "RUNNER OK fixture 0s"
    );
    let stale = read(clock.0);
    assert!(stale.is_open());
    assert_eq!(stale.id, missing.id);
    assert_eq!(stale.evidence["age_seconds"], 181);
}

/// The independent timer watcher sends each oversight fault to both fleet roles once.
#[test]
fn oversight_unit_faults_reach_routing_and_attended_session() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    let mut config = Config::parse(BUILTIN).unwrap();
    config.check.retain(|row| row.id == "oversight.unit");
    let mut probe = FakeProbe::default();
    for (suffix, properties) in [
        ("timer", "UnitFileState=disabled\nActiveState=inactive\n"),
        (
            "service",
            "Result=exit-code\nExecMainStatus=200\nActiveState=failed\n",
        ),
    ] {
        probe.commands.insert(
            format!("systemctl --user show pg-oversight.{suffix} --property=Result,ExecMainStatus,ActiveState,LastTriggerUSec,UnitFileState,LoadState"),
            (0, properties.into()),
        );
    }
    let runtime = Arc::new(Runtime {
        config,
        env: Default::default(),
        home: state.path().into(),
        host: "fixture".into(),
        roles: BTreeSet::from(["keeper".into()]),
        probe: Arc::new(probe),
    });
    let run = |now| {
        run_checks(
            &FakeClock(now),
            Arc::clone(&runtime),
            &store,
            None,
            Duration::from_secs(30),
        )
        .unwrap()
    };
    let report = run(10_000);
    let mut deliveries = Vec::new();
    let send = |role: &str, line: &str| {
        deliveries.push((role.to_owned(), line.to_owned()));
        Ok(())
    };
    let unrecorded = super::outbox::deliver(&store, &report.urgent, 10_000, send, &mut |_| ());
    assert!(unrecorded.is_empty());
    for role in ["attended-impl", "routing"] {
        let inbox = store.read().unwrap();
        let rows = inbox.list(role, 10_000);
        assert_eq!(rows.len(), 2);
        for unit in ["pg-oversight.timer", "pg-oversight.service"] {
            assert!(rows.iter().any(|row| row.summary.contains(unit)));
        }
        // Lines of one role and one check go as one message that counts them.
        let lines: Vec<_> = deliveries
            .iter()
            .filter(|(to, _)| to == role)
            .map(|(_, line)| line.as_str())
            .collect();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("oversight.unit 2 lines"), "{}", lines[0]);
    }
    let inbox = store.read().unwrap();
    assert!(inbox.still_owed("fixture", &[]).is_empty());
    assert!(run(10_360).urgent.is_empty());
}

/// A tracked retirement reaches the inbox even while the operator-order input is unavailable.
#[test]
fn overdue_retirement_enters_the_inbox_with_its_decision_and_paths() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    std::fs::create_dir(root.join("configuration")).unwrap();
    std::fs::write(
        root.join("configuration/retired.toml"),
        r#"
[[retired]]
name = "fixture"
decision = "D-1"
date = "2020-01-01"
patterns = ["retired_operation"]
paths = ["source.txt"]
allowed = {}
"#,
    )
    .unwrap();
    std::fs::write(root.join("source.txt"), "retired_operation\n").unwrap();
    for args in [
        ["init", "-q"].as_slice(),
        &["add", "configuration/retired.toml", "source.txt"],
        &["commit", "-qm", "retirement fixture"],
    ] {
        let output = Command::new("git")
            .current_dir(root)
            .envs([
                ("GIT_AUTHOR_NAME", "Fixture"),
                ("GIT_AUTHOR_EMAIL", "fixture@example.test"),
                ("GIT_COMMITTER_NAME", "Fixture"),
                ("GIT_COMMITTER_EMAIL", "fixture@example.test"),
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
    }
    let store = Store::new(&root.join("inbox"));
    let runtime = Runtime {
        env: [("PG_ALPHA_REPO".into(), root.to_string_lossy().into_owned())].into(),
        home: root.into(),
        host: "fixture".into(),
        roles: BTreeSet::new(),
        config: Config::parse(BUILTIN).unwrap(),
        probe: Arc::new(FakeProbe::default()),
    };
    let clock = FakeClock(1_600_000_000);
    let report = run_checks(
        &clock,
        Arc::new(runtime),
        &store,
        Some("retirement.overdue"),
        Duration::from_secs(120),
    )
    .unwrap();
    assert_eq!(report.checked, 1);
    let inbox = store.read().unwrap();
    let rows = inbox.list("attended-impl", clock.0);
    let retirement = rows
        .iter()
        .find(|row| row.check == "retirement.overdue")
        .expect("retirement finding");
    assert_eq!(retirement.evidence["decision"], "D-1");
    assert_eq!(retirement.evidence["paths"]["source.txt"], 1);
    assert_eq!(retirement.severity, Severity::Warn);
}

/// The timer starts checks in a checkout so their Git inputs resolve.
#[test]
fn scheduled_oversight_checks_start_in_the_checkout() {
    let service = include_str!("../../../../deploy/systemd/pg-oversight.service");
    assert!(
        service
            .lines()
            .any(|line| line == "WorkingDirectory=-%h/code/plangraph"),
        "the timer defaults to the home directory without a checkout setting"
    );
}

/// A forced `host.load` diagnoses; the schedule's baseline and the findings stay untouched.
#[test]
fn a_forced_host_load_run_writes_no_state_and_no_finding() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    let runtime = Runtime {
        env: Default::default(),
        home: state.path().into(),
        host: "fixture".into(),
        roles: BTreeSet::from(["keeper".into()]),
        config: Config::parse(BUILTIN).unwrap(),
        probe: Arc::new(FakeProbe::default()),
    };
    let report = run_checks(
        &FakeClock(10_000),
        Arc::new(runtime),
        &store,
        Some("host.load"),
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(report.checked, 1);
    assert!(!state.path().join("state/host.load.json").exists());
    assert!(store.read().unwrap().list("overseer", 10_000).is_empty());
}

/// The run's log record holds every name the finding line has no room for.
#[test]
fn the_run_record_holds_every_unchecked_name() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    let mut probe = FakeProbe::default();
    let refs: String = ["one", "two", "three"]
        .iter()
        .map(|lane| format!("refs/remotes/origin/lane/{lane} 0\n"))
        .collect();
    let repo = state.path().join("code/plangraph");
    probe.commands.insert(
        format!("git -C {} for-each-ref --format=%(refname) %(committerdate:unix) refs/remotes/origin/lane/", repo.display()),
        (0, refs),
    );
    let runtime = Runtime {
        env: Default::default(),
        home: state.path().into(),
        host: "fixture".into(),
        roles: BTreeSet::from(["keeper".into()]),
        config: Config::parse(BUILTIN).unwrap(),
        probe: Arc::new(probe),
    };
    run_checks(
        &FakeClock(200_000),
        Arc::new(runtime),
        &store,
        Some("keeper.waiting"),
        Duration::from_secs(5),
    )
    .unwrap();
    let log = std::fs::read_to_string(state.path().join("runs.jsonl")).unwrap();
    let record: serde_json::Value = serde_json::from_str(log.trim()).unwrap();
    let lanes = &record["not_checked"]["keeper.waiting"]["lanes"];
    assert_eq!(lanes.as_array().unwrap().len(), 3, "{record}");
}

/// A forced `host.load` neither updates nor sends what earlier runs left open or unsent.
#[test]
fn a_forced_host_load_run_leaves_earlier_lines_and_receipts_alone() {
    let home = tempfile::tempdir().unwrap();
    let store = Store::new(&home.path().join(".local/state/plangraph/oversight"));
    let client = home.path().join(".local/bin");
    std::fs::create_dir_all(&client).unwrap();
    let sent = home.path().join("sent");
    pg_worker_core::executable_test_support::write_private_executable(
        client.join("fleet-msg"),
        format!(
            "#!/bin/sh\n: > '{}'\necho 'sent 1f seq=1'\n",
            sent.display()
        ),
    );
    let now = chrono::Utc::now().timestamp();
    let to = ["overseer".to_owned()];
    let flood = Reading {
        host: "fixture",
        check: "oversight.flood",
        probe: None,
        dedup: "<check>:<host>",
        to: &to,
        now,
        period: RUNNER_PERIOD,
        clear_after: 3,
    };
    store
        .edit(|inbox| {
            let line = Signal::new("", Severity::Urgent, "an earlier line");
            let change = inbox.observe(&flood, vec![line]);
            inbox.owe(&change.urgent);
            Ok(())
        })
        .unwrap();
    let runtime = Runtime {
        env: Default::default(),
        home: home.path().into(),
        host: "fixture".into(),
        roles: BTreeSet::from(["keeper".into()]),
        config: Config::parse(BUILTIN).unwrap(),
        probe: Arc::new(FakeProbe::default()),
    };
    record_unrecorded(&store, &runtime, now, &["a lost receipt".into()]).unwrap();
    let lines = || {
        let inbox = store.read().unwrap();
        let rows = inbox.list("overseer", now).into_iter().cloned();
        rows.collect::<Vec<_>>()
    };
    let before = lines();
    assert_eq!(before.len(), 2);
    let env = [
        ("PG_HOST_ROLES", "keeper"),
        ("PLANGRAPH_HOST_NAME", "fixture"),
    ];
    let env = env.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let args = ["run", "--check", "host.load"].map(str::to_owned);
    assert_eq!(super::run(home.path(), &env.into(), &args), 0);
    assert_eq!(lines(), before);
    assert!(!sent.exists(), "a diagnostic sends nothing");
}
