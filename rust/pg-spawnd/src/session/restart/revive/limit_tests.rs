//! The limits of the restart pass: off switch, stops, rates, memory, boot, failed starts
//! and what cannot be read.

use super::tests::{Site, SID};
use serde_json::json;
use std::fs;

/// The off switch, a stopped role and a role placed elsewhere start nothing.
#[test]
fn the_off_switch_a_stopped_role_and_another_host_start_nothing() {
    for file in ["revive/off", "routing/stopped-roles/build.json"] {
        let this = Site::ended();
        this.write(file, "{}");
        this.passes(4, 60.0);
        assert!(this.starts().is_empty(), "{file}");
    }
    let this = Site::ended();
    this.write("routing/launch/build.json", r#"{"host": "box-b"}"#);
    this.passes(4, 60.0);
    assert!(this.starts().is_empty());
}

/// Three starts in an hour, then one alarm.
#[test]
fn at_most_three_starts_an_hour_then_one_alarm() {
    let this = Site::ended();
    this.passes(12, 200.0);
    assert_eq!(this.starts().len(), 3);
    let alerts = this.alerts.borrow();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("3 starts"), "{alerts:?}");
}

/// Too little or unreadable free memory, or a fresh boot, waits.
#[test]
fn little_memory_and_a_fresh_boot_wait() {
    let this = Site::ended();
    this.free(1999);
    this.passes(3, 60.0);
    fs::remove_file(this.path("proc/meminfo")).unwrap();
    this.passes(3, 60.0);
    this.free(8000);
    this.write("proc/uptime", "600.0 1.0\n");
    this.passes(3, 60.0);
    assert!(this.starts().is_empty());
    this.write("proc/uptime", "901.0 1.0\n");
    this.pass();
    assert_eq!(this.starts().len(), 1);
}

/// A start the launcher refuses, or a program that ends at once, is told with its words.
#[test]
fn a_failed_start_raises_an_alert_with_the_launchers_words() {
    let this = Site::ended();
    *this.start.borrow_mut() = (1, "duplicate session: build-0001".into());
    this.passes(2, 60.0);
    assert!(
        this.alerts.borrow()[0].contains("duplicate session"),
        "{:?}",
        this.alerts.borrow()
    );
    let this = Site::ended();
    this.dies.set(true);
    this.passes(2, 60.0);
    assert!(
        this.alerts.borrow()[0].contains("No conversation found"),
        "{:?}",
        this.alerts.borrow()
    );
}

/// A session record that cannot be read beside its running process stops every start.
#[test]
fn an_unreadable_record_of_a_running_process_starts_nothing() {
    let this = Site::ended();
    this.process(20, &["claude"]);
    this.write("claude/sessions/20.json", "{torn");
    this.passes(4, 60.0);
    assert!(this.starts().is_empty());
    this.end(20);
    this.passes(2, 60.0);
    assert_eq!(this.starts().len(), 1);
}

/// What the pass remembers and cannot read is not overwritten and starts nothing.
#[test]
fn an_unreadable_memory_starts_nothing() {
    let this = Site::ended();
    this.write("revive/sessions.json", "{torn");
    assert_eq!(this.pass().code, 1);
    this.passes(3, 60.0);
    assert!(this.starts().is_empty());
    assert_eq!(this.alerts.borrow().len(), 1);
    assert_eq!(
        fs::read_to_string(this.path("revive/sessions.json")).unwrap(),
        "{torn"
    );
}

/// A daemon job's arguments come from its job state.
#[test]
fn a_job_session_takes_its_arguments_from_the_job_state() {
    let this = Site::new();
    this.session(10, "build-0001", SID);
    let cwd = this.path("work");
    let record = json!({"pid": 10, "procStart": "777", "sessionId": SID, "name": "build-0001",
        "cwd": cwd, "jobId": "j1"});
    this.write("claude/sessions/10.json", &record.to_string());
    fs::create_dir_all(this.path("claude/jobs/j1")).unwrap();
    this.write(
        "claude/jobs/j1/state.json",
        r#"{"respawnFlags": ["--effort", "high", "--permission-mode=auto"]}"#,
    );
    this.pass();
    this.end(10);
    this.passes(3, 60.0);
    let command = this.starts()[0].join(" ");
    assert!(
        command.contains("--effort high --permission-mode=auto"),
        "{command}"
    );
}

/// Without apply nothing is written and nothing started.
#[test]
fn a_dry_run_writes_and_starts_nothing() {
    let this = Site::ended();
    let before = fs::read(this.path("revive/sessions.json")).unwrap();
    this.run_pass(false);
    assert_eq!(fs::read(this.path("revive/sessions.json")).unwrap(), before);
    assert!(this.commands.borrow().is_empty());
}
