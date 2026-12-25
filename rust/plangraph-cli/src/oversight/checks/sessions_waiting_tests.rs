//! `sessions.waiting`: what stands still, what a writer ends and what cannot be read.
use super::super::clock::FakeClock;
use super::super::config;
use super::super::finding::{Finding, Remind, Severity};
use super::super::inbox::{Reading, Store};
use super::super::runner::{run_checks, Runtime};
use super::super::send::delivery;
use super::sessions_waiting::{absences, ID};
use super::Observation;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

mod fixture;
use fixture::*;

#[test]
fn an_idle_project_with_ready_items_is_reported_with_its_last_activity() {
    let mut fleet = Fleet::new();
    fleet.here(
        json!([]),
        json!([{"repository":"acme/demo","kind":"commit","at":ago(75)}]),
    );
    let seen = fleet.idle_for(61);
    assert!(seen.complete, "{:?}", seen.blind);
    assert_eq!(subjects(&seen), ["project:demo"]);
    let signal = &seen.signals[0];
    assert_eq!(signal.severity, Severity::Urgent);
    assert_eq!(signal.remind, Some(Remind::Hourly));
    assert_eq!(
        signal.summary,
        "demo stands still: 2 items ready, no writer since 2027-01-15T06:59:00Z; \
         last activity commit at 2027-01-15T06:45:00Z"
    );
}

#[test]
fn paused_blocked_and_recent_projects_are_not_reported() {
    let mut fleet = Fleet::new();
    fleet.ready = vec![("parked".into(), 3)];
    assert_eq!(subjects(&fleet.idle_for(61)), [""; 0], "paused");

    fleet.ready = Vec::new();
    fleet.items = vec![("demo".into(), "open".into(), ago(90))];
    assert_eq!(subjects(&fleet.idle_for(61)), [""; 0], "only blocked items");

    fleet.ready = vec![("demo".into(), 2)];
    let seen = fleet.run(NOW, since("demo", ago(59)));
    assert_eq!(subjects(&seen), [""; 0], "a writer seen 59 minutes ago");

    for (kind, state) in [("commit", None), ("state change", Some("done"))]
        .into_iter()
        .chain([("state change", Some("claimed"))])
    {
        let mut fleet = Fleet::new();
        match state {
            Some(state) => fleet.items = vec![("demo".into(), state.into(), ago(5))],
            None => fleet.here(
                json!([]),
                json!([{"repository":"acme/demo","kind":kind,"at":ago(5)}]),
            ),
        }
        let seen = fleet.run(NOW, since("demo", ago(61)));
        assert_eq!(subjects(&seen), ["project:demo"], "{kind} {state:?}");
        let last = format!("last activity {kind} at {}", stamp(ago(5)));
        assert!(seen.signals[0].summary.ends_with(&last), "{kind} {state:?}");
    }
}

#[test]
fn items_closing_every_ten_minutes_do_not_excuse_a_project_without_a_writer() {
    let mut fleet = Fleet::new();
    let mut data = Value::Null;
    for minutes in (1..=61).rev().step_by(10) {
        fleet.items = vec![("demo".into(), "done".into(), ago(minutes))];
        data = fleet.run(ago(minutes), data).data;
    }
    fleet.items = vec![("demo".into(), "done".into(), ago(1))];
    assert_eq!(subjects(&fleet.run(NOW, data)), ["project:demo"]);
}

#[test]
fn a_push_five_minutes_ago_without_a_writer_is_reported() {
    let mut fleet = Fleet::new();
    fleet.there(
        json!([]),
        json!([{"repository":"acme/demo","kind":"commit","at":ago(5)}]),
    );
    assert_eq!(subjects(&fleet.idle_for(61)), ["project:demo"]);
}

#[test]
fn a_writer_on_another_computer_counts() {
    let mut fleet = Fleet::new();
    fleet.there(json!([{"repository":"acme/demo"}]), json!([]));
    let seen = fleet.idle_for(61);
    assert_eq!(subjects(&seen), [""; 0]);
    assert!(seen.data["since"].as_object().unwrap().is_empty());
    let mut fleet = Fleet::new();
    fleet.there(json!([{"project":"demo"}]), json!([]));
    assert_eq!(subjects(&fleet.idle_for(61)), [""; 0], "named by its item");
    let mut fleet = Fleet::new();
    let site = fleet.home.path().join(".config/plangraph/site.toml");
    std::fs::write(site, "[projects.demo]\n").unwrap();
    fleet.there(json!([{"repository":"acme/demo"}]), json!([]));
    assert_eq!(subjects(&fleet.run(NOW, since("demo", ago(61)))), [""; 0]);
}

#[test]
fn an_unreadable_computer_is_blind_named_and_reported_the_second_time() {
    let mut fleet = Fleet::new();
    let first = fleet.run(ago(61), Value::Null);
    fleet
        .probe
        .commands
        .insert(REMOTE.into(), (255, String::new()));
    let once = fleet.run(ago(30), first.data);
    assert!(!once.complete);
    assert!(once.blind.as_deref().unwrap().contains("beta-box"));
    assert_eq!(subjects(&once), [""; 0], "not idle from missing data");
    assert_eq!(once.data["since"]["demo"], ago(61), "the clock goes on");
    let twice = fleet.run(NOW, once.data);
    assert_eq!(subjects(&twice), ["unreadable:beta-box"]);
    let signal = &twice.signals[0];
    assert_eq!(signal.severity, Severity::Urgent);
    assert!(signal.summary.contains("beta-box"), "{}", signal.summary);
    assert!(signal.summary.contains("demo"), "{}", signal.summary);
    fleet.there(json!([]), json!([]));
    let back = fleet.run(NOW + 600, twice.data);
    assert_eq!(subjects(&back), ["project:demo"], "since the first time");
}

#[test]
fn a_state_line_that_waits_does_not_excuse() {
    let mut fleet = Fleet::new();
    fleet.state_file("## For the overseer\n- demo is waiting for the quota\n");
    assert_eq!(subjects(&fleet.idle_for(61)), ["project:demo"]);
}

/// File the signals as the runner does and hand over what is due.
fn deliver(store: &Store, seen: &Observation, at: i64) -> usize {
    store
        .edit(|inbox| {
            let reading = Reading {
                host: "alpha-box",
                check: ID,
                probe: None,
                dedup: "sessions.waiting:<host>:<subject>",
                to: &["overseer".into()],
                now: at,
                period: 600,
                clear_after: 1,
            };
            let absent: Vec<_> = absences(&seen.data);
            let change = inbox.observe_with_known_absences(
                &reading,
                seen.signals.clone(),
                seen.complete,
                &absent,
            );
            inbox.owe(&change.urgent);
            change
                .urgent
                .iter()
                .for_each(|line| inbox.handed_over(line));
            Ok(change.urgent.len())
        })
        .unwrap()
}

#[test]
fn a_standing_project_is_sent_again_every_hour_and_cleared_by_a_writer() {
    let mut fleet = Fleet::new();
    let spool = tempfile::tempdir().unwrap();
    let store = Store::new(spool.path());
    let first = fleet.run(ago(61), Value::Null);
    let seen = fleet.run(NOW, first.data);
    assert_eq!(deliver(&store, &seen, NOW), 1);
    let soon = fleet.run(NOW + 600, seen.data);
    assert_eq!(deliver(&store, &soon, NOW + 600), 0);
    let later = fleet.run(NOW + 3600, soon.data);
    assert_eq!(deliver(&store, &later, NOW + 3600), 1);
    fleet.there(json!([{"repository":"acme/demo"}]), json!([]));
    // Another computer's failure does not keep open what a seen writer ends.
    fleet
        .probe
        .commands
        .insert(fleet.local(), (1, String::new()));
    let written = fleet.run(NOW + 4200, later.data);
    assert!(!written.complete);
    deliver(&store, &written, NOW + 4200);
    let inbox = store.read().unwrap();
    let rows = inbox.list("overseer", NOW + 4200);
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].is_open());
}

#[test]
fn a_project_with_ready_items_outside_the_site_table_is_reported_as_not_configured() {
    let mut fleet = Fleet::new();
    fleet.ready = vec![("stray".into(), 1)];
    let seen = fleet.run(NOW, Value::Null);
    assert_eq!(subjects(&seen), ["project:stray"]);
    assert_eq!(seen.signals[0].severity, Severity::Urgent);
    assert!(seen.signals[0].summary.contains("not configured"));
}

#[test]
fn an_old_unanswered_question_is_reported_with_file_and_line() {
    let mut fleet = Fleet::new();
    fleet.ready = Vec::new();
    let text = format!(
        "# State\n\n## For the overseer\n\n\
         - {} may the batch land?\n\
         - {} Q-7 which host | default tower-1\n  ANSWER: yes\n\
         - {} young question?\n\
         - no stamp yet?\n\
         - a note, not a question\n\n## Later\n- {} outside the section?\n",
        minute(ago(61)),
        minute(ago(90)),
        minute(ago(59)),
        minute(ago(90)),
    );
    fleet.state_file(&text);
    let seen = fleet.run(NOW, Value::Null);
    assert!(seen.complete, "{:?}", seen.blind);
    assert_eq!(seen.signals.len(), 1);
    let signal = &seen.signals[0];
    assert!(signal.subject.starts_with("question:"));
    assert_eq!(signal.severity, Severity::Urgent);
    let place = format!("{}:5", fleet.state.display());
    assert!(signal.summary.contains(&place), "{}", signal.summary);
    let next = fleet.run(NOW + 3660, seen.data);
    let lines: Vec<_> = next.signals.iter().map(|s| &s.summary).collect();
    assert_eq!(
        lines.len(),
        3,
        "the unstamped line ages from its first sight: {lines:?}"
    );
}

#[test]
fn an_unreadable_input_is_blind_never_quiet() {
    let mut fleet = Fleet::new();
    fleet.probe.files.clear();
    let seen = fleet.run(NOW, Value::Null);
    assert!(!seen.complete);
    assert!(seen.blind.unwrap().contains("STATE.md"));

    let mut fleet = Fleet::new();
    fleet.probe.commands.remove(&fleet.local());
    let seen = fleet.idle_for(61);
    assert!(seen.blind.as_deref().unwrap().contains("alpha-box"));
    assert!(!subjects(&seen).contains(&"project:demo"));

    let mut fleet = Fleet::new();
    let first = fleet.run(ago(61), Value::Null);
    fleet.keeper_down = true;
    let seen = fleet.run(NOW, first.data);
    assert!(seen.blind.as_deref().unwrap().contains("keeper"));
    assert_eq!(subjects(&seen), [""; 0]);
    assert_eq!(seen.data["since"]["demo"], ago(61));

    let mut fleet = Fleet::new();
    let site = fleet.home.path().join(".config/plangraph/site.toml");
    std::fs::write(site, "[projects.demo]\nrepository = \"acme/demo\"\n").unwrap();
    let seen = fleet.run(NOW, Value::Null);
    assert!(seen.blind.unwrap().contains("state files"));
}

/// Both parts with an invented client: a project idle for 61 minutes is one message for the
/// overseer that names it. Without a client it is one finding, and the line is not lost.
#[cfg(unix)]
#[test]
fn an_idle_project_reaches_the_overseer_as_one_message() {
    for installed in [true, false] {
        let mut fleet = Fleet::new();
        fleet.keeper();
        let (home, probe) = (fleet.home.path(), std::mem::take(&mut fleet.probe));
        let runtime = std::sync::Arc::new(Runtime {
            config: config::Config::parse(config::BUILTIN).unwrap(),
            env: Default::default(),
            home: home.into(),
            host: "alpha-box".into(),
            roles: std::collections::BTreeSet::from(["keeper".into()]),
            probe: std::sync::Arc::new(probe),
        });
        let inbox = tempfile::tempdir().unwrap();
        let store = Store::new(inbox.path());
        let taken = home.join("taken");
        let install = || {
            let tools = home.join("code/plangraph/tools");
            std::fs::create_dir_all(&tools).unwrap();
            let script = format!(
                "#!/bin/sh\necho \"$2 $3\" >> {}\necho 'sent 1f seq=7'\n",
                taken.display()
            );
            pg_worker_core::executable_test_support::write_private_executable(
                tools.join("fleet-msg"),
                &script,
            );
        };
        let pass = |now| {
            let report = run_checks(
                &FakeClock(now),
                std::sync::Arc::clone(&runtime),
                &store,
                Some(ID),
                Duration::from_secs(30),
            )
            .unwrap();
            let end = Instant::now() + Duration::from_secs(30);
            let spool = home.join("spool");
            delivery(
                &store,
                &runtime,
                now,
                &spool,
                &report.urgent,
                end,
                &mut |_| (),
            )
            .unwrap();
        };
        let messages = || std::fs::read_to_string(&taken).unwrap_or_default();
        let owed = || store.read().unwrap().still_owed("alpha-box", &[]);
        if installed {
            install();
        }
        pass(ago(61));
        assert_eq!(messages(), "", "not yet idle for an hour");
        pass(NOW);
        if !installed {
            assert_eq!(owed().len(), 1, "no line is lost");
            let inbox = store.read().unwrap();
            let rows = inbox.list("overseer", NOW);
            let client = |row: &&&Finding| row.summary.contains("fleet-msg client");
            assert_eq!(rows.iter().filter(client).count(), 1);
            install();
            pass(NOW + 60);
        }
        let messages = messages();
        assert_eq!(messages.lines().count(), 1, "{messages}");
        assert!(messages.starts_with("overseer URGENT "), "{messages}");
        assert!(messages.contains("demo"), "{messages}");
        assert!(owed().is_empty());
    }
}
