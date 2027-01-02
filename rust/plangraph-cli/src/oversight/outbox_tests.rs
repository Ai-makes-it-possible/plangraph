use super::*;
use crate::oversight::config::{Config, BUILTIN};
use crate::oversight::finding::{Severity, Signal};
use crate::oversight::inbox::Reading;
use crate::oversight::probe_fake::FakeProbe;
use crate::oversight::runner::Runtime;
use crate::oversight::send::delivery;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// 2027-01-15T08:00:00Z.
const NOW: i64 = 1_800_000_000;

/// File `count` findings of one check for one role as due lines of the time `at`.
fn file(store: &Store, check: &str, role: &str, count: usize, at: i64) -> Vec<Finding> {
    observe(store, check, role, 0..count, Severity::Urgent, at)
}

fn observe(
    store: &Store,
    check: &str,
    role: &str,
    subjects: std::ops::Range<usize>,
    severity: Severity,
    at: i64,
) -> Vec<Finding> {
    let to = [role.to_owned()];
    let dedup = format!("{check}:<subject>:<host>");
    let mut urgent = Vec::new();
    for batch in subjects.collect::<Vec<_>>().chunks(20) {
        store
            .edit(|inbox| {
                let reading = Reading {
                    host: "fixture",
                    check,
                    probe: None,
                    dedup: &dedup,
                    to: &to,
                    now: at,
                    period: 60,
                    clear_after: 1,
                };
                let signal = |n: &usize| {
                    let summary = format!("thing {n} of {check}");
                    Signal::new(&format!("{role}-{n}"), severity, &summary)
                };
                let signals = batch.iter().map(signal).collect();
                let seen = inbox.observe_with_known_absences(&reading, signals, false, &[]);
                inbox.owe(&seen.urgent);
                urgent.extend(seen.urgent);
                Ok(())
            })
            .unwrap();
    }
    urgent
}

/// One delivery to a bus that answers `reply`: the messages it got and the log.
fn run(
    store: &Store,
    urgent: &[Finding],
    now: i64,
    reply: Result<(), String>,
) -> (Vec<(String, String)>, Vec<String>) {
    let (mut sends, mut logs) = (Vec::new(), Vec::new());
    let send = |role: &str, message: &str| {
        sends.push((role.to_owned(), message.to_owned()));
        reply.clone()
    };
    let unrecorded = deliver(store, urgent, now, send, &mut |line| {
        logs.push(line.to_owned())
    });
    assert!(unrecorded.is_empty(), "{unrecorded:?}");
    (sends, logs)
}

fn owed(store: &Store) -> Vec<Finding> {
    store.read().unwrap().still_owed("fixture", &[])
}

/// Fifty lines of each of two roles, half of each check.
fn hundred(store: &Store) -> Vec<Finding> {
    let mut urgent = Vec::new();
    for role in ["overseer", "routing"] {
        for check in ["a.check", "b.check"] {
            urgent.extend(file(store, check, role, 25, NOW - 600));
        }
    }
    assert_eq!(urgent.len(), 100);
    urgent
}

#[test]
fn a_hundred_lines_of_two_checks_and_two_roles_go_as_two_messages() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let urgent = hundred(&store);
    let (sends, logs) = run(&store, &urgent, NOW, Ok(()));
    assert_eq!(sends.len(), 2, "{sends:?}");
    for (role, message) in &sends {
        let list = format!("plangraph oversight inbox --role {role} --open --actionable");
        assert!(message.contains(&list), "{message}");
        for check in ["a.check 25 lines", "b.check 25 lines"] {
            assert!(message.contains(check), "{message}");
        }
        assert!(
            message.contains("oldest 2027-01-15T07:50Z, newest 2027-01-15T07:50Z"),
            "{message}"
        );
    }
    assert!(
        owed(&store).is_empty(),
        "every line of a group has a receipt"
    );
    assert!(logs.is_empty());
}

#[test]
fn two_failed_units_of_one_owner_are_each_named_in_the_message_that_records_them() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let urgent = file(&store, "units.failed", "overseer", 2, NOW - 60);
    let (sends, _) = run(&store, &urgent, NOW, Ok(()));
    assert_eq!(sends.len(), 1, "{sends:?}");
    for line in &urgent {
        assert!(sends[0].1.contains(&line.id), "{}", sends[0].1);
        assert!(sends[0].1.contains(&line.summary), "{}", sends[0].1);
    }
    assert!(owed(&store).is_empty(), "both lines have their receipt");
}

#[test]
fn groups_that_do_not_fit_are_counted_and_the_message_is_never_cut() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let mut urgent = Vec::new();
    for check in [
        "a.check", "b.check", "c.check", "d.check", "e.check", "f.check",
    ] {
        urgent.extend(file(&store, check, "overseer", 4, NOW - 60));
    }
    let (sends, _) = run(&store, &urgent, NOW, Ok(()));
    let message = &sends[0].1;
    assert!(message.chars().count() <= MESSAGE_CHARS, "{message}");
    assert!(
        message.contains("f.check"),
        "the last check is not cut off: {message}"
    );
    assert!(message.contains("lines, oldest"), "{message}");
    assert!(owed(&store).is_empty());
}

#[test]
fn a_line_older_than_a_day_is_counted_and_not_sent() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let mut urgent = file(&store, "a.check", "overseer", 1, NOW - 90_000);
    urgent.extend(file(&store, "b.check", "overseer", 1, NOW - 60));
    let (sends, _) = run(&store, &urgent, NOW, Ok(()));
    let message = &sends[0].1;
    assert_eq!(sends.len(), 1);
    assert!(!message.contains("thing 0 of a.check"), "{message}");
    assert!(message.contains("thing 0 of b.check"), "{message}");
    assert!(message.contains("1 older than a day not sent"), "{message}");
    assert!(owed(&store).is_empty());
    let inbox = store.read().unwrap();
    assert_eq!(
        inbox.list("overseer", NOW).len(),
        2,
        "it stays in the inbox"
    );

    let old = file(&store, "c.check", "routing", 1, NOW - 90_000);
    let (sends, _) = run(&store, &old, NOW, Ok(()));
    assert!(!sends[0].1.contains("thing 0"), "{sends:?}");
    assert!(sends[0].1.contains("1 older than a day not sent"));
}

#[test]
fn an_old_finding_that_becomes_urgent_today_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    observe(
        &store,
        "a.check",
        "overseer",
        0..1,
        Severity::Warn,
        NOW - 200_000,
    );
    let urgent = file(&store, "a.check", "overseer", 1, NOW - 60);
    let (sends, _) = run(&store, &urgent, NOW, Ok(()));
    assert!(sends[0].1.contains("thing 0 of a.check"), "{sends:?}");
}

#[test]
fn a_cleared_or_acknowledged_line_is_never_sent() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let mut urgent = file(&store, "a.check", "overseer", 1, NOW - 60);
    urgent.extend(file(&store, "b.check", "overseer", 1, NOW - 60));
    store
        .edit(|inbox| {
            inbox.ack(&urgent[0].id, "overseer", NOW, Some("K"), None, None)?;
            inbox.handed_over(&urgent[1]);
            let reading = Reading {
                host: "fixture",
                check: "b.check",
                probe: None,
                dedup: "b.check:<subject>:<host>",
                to: &["overseer".into()],
                now: NOW,
                period: 60,
                clear_after: 1,
            };
            inbox.observe(&reading, Vec::new());
            Ok(())
        })
        .unwrap();
    let (sends, logs) = run(&store, &urgent, NOW, Ok(()));
    assert!(sends.is_empty(), "{sends:?}");
    assert!(logs.is_empty());
}

#[test]
fn a_refused_group_is_due_again_as_a_whole() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let urgent = file(&store, "a.check", "overseer", 3, NOW - 60);
    let (_, logs) = run(&store, &urgent, NOW, Err("unavailable".into()));
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert!(logs[0].starts_with("NOTIFY-FAILED "));
    let due = owed(&store);
    assert_eq!(due.len(), 3);
    let (sends, _) = run(&store, &due, NOW + 60, Ok(()));
    assert_eq!(sends.len(), 1);
    assert!(sends[0].1.contains("a.check 3 lines"), "{sends:?}");
    assert!(owed(&store).is_empty());
}

#[test]
fn a_client_that_cannot_start_is_tried_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let urgent = hundred(&store);
    let error = format!("{CANNOT_START}: gone");
    let (sends, _) = run(&store, &urgent, NOW, Err(error));
    assert_eq!(sends.len(), 1);
    assert_eq!(owed(&store).len(), 100);
}

/// Where the default checkout of a home holds the client.
fn client(home: &Path, script: &str) -> PathBuf {
    let tools = home.join("code/plangraph/tools");
    std::fs::create_dir_all(&tools).unwrap();
    let path = tools.join("fleet-msg");
    pg_worker_core::executable_test_support::write_private_executable(path.clone(), script);
    path
}

/// One delivery as the runner makes it from `home`, and its log.
fn from_home(store: &Store, home: &Path, urgent: &[Finding], now: i64) -> Vec<String> {
    let runtime = Runtime {
        env: Default::default(),
        home: home.into(),
        host: "fixture".into(),
        roles: Default::default(),
        config: Config::parse(BUILTIN).unwrap(),
        probe: std::sync::Arc::new(FakeProbe::default()),
    };
    let (spool, end) = (home.join("spool"), Instant::now() + Duration::from_secs(30));
    let mut logs = Vec::new();
    delivery(store, &runtime, now, &spool, urgent, end, &mut |line| {
        logs.push(line.to_owned())
    })
    .unwrap();
    logs
}

fn client_findings(store: &Store) -> Vec<(bool, String)> {
    let inbox = store.read().unwrap();
    let rows = inbox.list("overseer", NOW);
    let blind = rows.iter().filter(|row| row.check == "oversight.blind");
    blind
        .map(|row| (row.is_open(), row.summary.clone()))
        .collect()
}

/// A missing client, and one that no send can start, are one finding and one log line for a
/// run, however many lines wait; none of them is lost.
#[test]
fn a_client_that_is_missing_or_cannot_start_is_one_finding_and_one_log_line() {
    for script in [None, Some("#!/nonexistent/interpreter\n")] {
        let (home, inbox) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let store = Store::new(inbox.path());
        let urgent = hundred(&store);
        let path = home.path().join("code/plangraph/tools/fleet-msg");
        if let Some(script) = script {
            client(home.path(), script);
        }
        for now in [NOW, NOW + 60] {
            let logs = from_home(&store, home.path(), &urgent, now);
            assert_eq!(logs.len(), 1, "{script:?}: {logs:?}");
            assert!(logs[0].contains("NOTIFY-FAILED "), "{logs:?}");
            assert!(logs[0].contains(&path.display().to_string()), "{logs:?}");
            assert!(logs[0].contains("100 lines wait"), "{logs:?}");
        }
        let found = client_findings(&store);
        assert_eq!(found.len(), 1, "{found:?}");
        let summary = &found[0].1;
        assert!(summary.contains("fixture"), "{summary}");
        assert!(summary.contains("100 lines"), "{summary}");
        assert!(summary.contains("fleet-msg"), "{summary}");
        assert_eq!(owed(&store).len(), 100);

        let taken = home.path().join("taken");
        let script = format!(
            "#!/bin/sh\necho \"$2 $3\" >> {}\necho 'sent 1f seq=7'\n",
            taken.display()
        );
        client(home.path(), &script);
        let logs = from_home(&store, home.path(), &owed(&store), NOW + 120);
        assert!(logs.is_empty(), "{logs:?}");
        assert_eq!(std::fs::read_to_string(taken).unwrap().lines().count(), 2);
        assert!(owed(&store).is_empty());
        assert!(!client_findings(&store)[0].0, "a working client clears it");
    }
}

#[test]
fn a_bus_that_stays_down_holds_one_queued_copy_for_each_role() {
    let (home, inbox) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let store = Store::new(inbox.path());
    let urgent = hundred(&store);
    client(
        home.path(),
        "#!/bin/sh\nif [ \"$2\" != --msg-id ]; then\n\
         printf '{\"msg_id\":\"m%s\",\"to\":\"%s\",\"text\":\"t\",\"created\":1}' $$ \"$2\" \
         > \"$FLEET_MSG_SPOOL/m$$.json\"\nfi\necho 'queued 1f (will retry)'\n",
    );
    for now in [NOW, NOW + 60, NOW + 120] {
        from_home(&store, home.path(), &urgent, now);
    }
    let queued = std::fs::read_dir(home.path().join("spool")).unwrap();
    let copies = queued
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"));
    assert_eq!(copies.count(), 2);
    assert_eq!(owed(&store).len(), 100);
}

/// A config that cannot be read may name another client: the error is said, and the lines still
/// go out by the default one, or nothing could tell of it.
#[test]
fn a_broken_site_config_is_named_and_the_lines_still_go_out() {
    let (home, inbox) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let store = Store::new(inbox.path());
    let urgent = hundred(&store);
    let config = home.path().join(".config/plangraph");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("site.toml"), "[paths\n").unwrap();
    client(home.path(), "#!/bin/sh\necho 'sent 1f seq=7'\n");
    let logs = from_home(&store, home.path(), &urgent, NOW);
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert!(logs[0].contains("site config invalid"), "{logs:?}");
    assert!(owed(&store).is_empty());
}

#[test]
fn a_client_gone_after_one_role_counts_only_what_still_waits() {
    let (home, inbox) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let store = Store::new(inbox.path());
    let urgent = hundred(&store);
    client(home.path(), "#!/bin/sh\nrm \"$0\"\necho 'sent 1f seq=7'\n");
    let logs = from_home(&store, home.path(), &urgent, NOW);
    let waiting = owed(&store);
    assert_eq!(waiting.len(), 50);
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert!(logs[0].contains("50 lines wait"), "{logs:?}");
    let named = logs[0].split(' ').nth(1).unwrap();
    assert!(waiting.iter().any(|line| line.id == named), "{logs:?}");
}
