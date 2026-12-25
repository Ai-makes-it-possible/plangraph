//! The limits of the restart pass: off switch, stops, rates, memory, boot, failed starts
//! and what cannot be read.

use super::tests::{Site, SID};
use crate::session::restart::lifecycle::Host;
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

/// Without apply nothing is written and nothing started; the start it would get is printed.
#[test]
fn a_dry_run_writes_and_starts_nothing() {
    let this = Site::ended();
    let looks = |expected: &str| {
        let before = fs::read(this.path("revive/sessions.json")).unwrap();
        let commands = this.commands.borrow().len();
        let lines = this.run_pass(false).lines;
        assert!(lines.iter().any(|l| l == expected), "{expected}: {lines:?}");
        assert_eq!(fs::read(this.path("revive/sessions.json")).unwrap(), before);
        assert_eq!(this.commands.borrow().len(), commands);
    };
    looks("START build build-0001 [dry-run, after another look]");
    this.pass();
    this.wait(60.0);
    looks("START build build-0001 [dry-run]");
    assert!(this.starts().is_empty());
}

/// A stop or the off switch made while a pass looks up the conversation is still honoured.
#[test]
fn a_stop_made_during_the_pass_starts_nothing() {
    for file in ["revive/off", "routing/stopped-roles/build.json"] {
        let this = Site::ended();
        this.passes(1, 60.0);
        this.on_turn.set(Some(file));
        this.pass();
        assert!(this.path(file).exists(), "{file} was made during the pass");
        assert!(this.starts().is_empty(), "{file}");
    }
}

/// A process that has exited and waits to be reaped is no session and blocks nothing.
#[test]
fn an_exited_process_that_waits_to_be_reaped_is_no_session() {
    let this = Site::new();
    this.session(10, "build-0001", SID);
    this.pass();
    let zombie = |pid: u32| {
        let fields = vec!["0"; 18].join(" ");
        this.write(
            &format!("proc/{pid}/stat"),
            &format!("{pid} (claude) Z {fields} 777 0\n"),
        );
    };
    zombie(10);
    this.process(20, &["claude"]);
    this.write("claude/sessions/20.json", "{torn");
    zombie(20);
    this.passes(3, 60.0);
    assert_eq!(this.starts().len(), 1);
}

/// An alert that is told once is not pushed every pass when the memory cannot note it.
#[test]
fn an_alert_that_cannot_be_noted_is_not_pushed_every_pass() {
    // SAFETY: geteuid has no arguments. Root may write whatever the mode says.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let this = Site::new();
    // The first look is noted; after that the memory takes no more writes.
    this.pass();
    let memory = this.path("revive");
    let writable = fs::metadata(&memory).unwrap().permissions();
    let mut sealed = writable.clone();
    sealed.set_readonly(true);
    fs::set_permissions(&memory, sealed).unwrap();
    // The made-up clock starts on a full hour.
    this.wait(600.0);
    this.passes(5, 60.0);
    assert!(
        this.alerts.borrow().is_empty(),
        "{:?}",
        this.alerts.borrow()
    );
    this.wait(3600.0 - 900.0);
    this.pass();
    assert_eq!(this.alerts.borrow().len(), 1, "once an hour it is told");
    fs::set_permissions(&memory, writable).unwrap();
}

/// What tmux cannot do after a start is told, and a dead session is still removed.
#[test]
fn a_tmux_command_that_fails_after_the_start_is_told() {
    for (verb, dies, told) in [
        ("capture-pane", true, "its output is unreadable"),
        (
            "kill-session",
            true,
            "the dead tmux session =build-0001: is left",
        ),
        ("set-option", false, "keeps remain-on-exit"),
    ] {
        let this = Site::ended();
        this.dies.set(dies);
        this.fails.set(Some(verb));
        this.passes(2, 60.0);
        let alerts = this.alerts.borrow();
        assert!(alerts[0].contains(told), "{verb}: {alerts:?}");
        let commands = this.commands.borrow();
        let killed = commands
            .iter()
            .any(|c| c.iter().any(|a| a == "kill-session"));
        assert_eq!(killed, dies, "{verb}: {commands:?}");
    }
}
