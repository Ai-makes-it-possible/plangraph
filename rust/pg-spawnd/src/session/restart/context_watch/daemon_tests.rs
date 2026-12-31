//! Every case of "which background workers run": roster absent, broken, present, daemon or not.

use super::{
    daemon::{answer, judge, Daemon, LIST_COMMAND},
    HostView,
};
use serde_json::{json, Value};
use std::{fs, path::Path};

/// A process folder of `root` with this command line, owned by the test's user.
fn process(root: &Path, pid: u32, argv: &[&str]) {
    let dir = root.join(pid.to_string());
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("cmdline"), format!("{}\0", argv.join("\0"))).unwrap();
}

/// No roster and no daemon is proof of no workers; a running daemon makes it unknown.
#[test]
fn a_missing_roster_counts_only_without_a_running_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let (roster, proc) = (dir.path().join("roster.json"), dir.path().join("proc"));
    process(&proc, 10, &["bash", "-c", "claude daemon run"]);
    process(&proc, 11, &["claude", "--resume", "x"]);
    assert!(matches!(judge(&roster, &proc), Daemon::Gone));
    for argv in [
        &["claude", "daemon", "run"][..],
        &["/opt/claude/versions/2.1.0", "daemon", "run"],
        &["node", "/lib/claude-code/cli.js", "daemon", "run"],
        &["claude daemon run"],
    ] {
        process(&proc, 12, argv);
        assert!(
            matches!(judge(&roster, &proc), Daemon::Silent(_)),
            "{argv:?}"
        );
    }
}

/// A process list that cannot be read says nothing.
#[test]
fn an_unreadable_process_list_is_not_proof_of_no_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let roster = dir.path().join("roster.json");
    assert!(matches!(
        judge(&roster, &dir.path().join("no-proc")),
        Daemon::Silent(_)
    ));
}

/// A roster that is there but cannot be read or parsed is never "no workers".
#[test]
fn a_roster_that_cannot_be_read_or_parsed_stays_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let (roster, proc) = (dir.path().join("roster.json"), dir.path().join("proc"));
    fs::create_dir_all(&proc).unwrap();
    fs::create_dir(&roster).unwrap();
    assert!(matches!(judge(&roster, &proc), Daemon::Broken(_)));
    fs::remove_dir(&roster).unwrap();
    fs::write(&roster, "{torn").unwrap();
    assert!(matches!(judge(&roster, &proc), Daemon::Broken(_)));
    fs::write(&roster, r#"{"workers":{}}"#).unwrap();
    assert!(matches!(judge(&roster, &proc), Daemon::Workers(_)));
}

#[test]
fn a_roster_symlink_to_a_regular_file_is_readable() {
    let dir = tempfile::tempdir().unwrap();
    let roster = dir.path().join("roster.json");
    let target = dir.path().join("workers.json");
    fs::write(&target, r#"{"workers":{"job":{"pid":17}}}"#).unwrap();
    std::os::unix::fs::symlink(&target, &roster).unwrap();
    assert!(
        matches!(judge(&roster, dir.path()), Daemon::Workers(workers)
        if workers["job"]["pid"] == 17)
    );
    fs::remove_file(&target).unwrap();
    assert!(matches!(judge(&roster, dir.path()), Daemon::Broken(_)));
    fs::create_dir(&target).unwrap();
    assert!(matches!(judge(&roster, dir.path()), Daemon::Broken(_)));
}

/// What another computer's answer says, with its daemon probe.
fn view(rows: Value, probe: &str) -> HostView {
    answer(format!("{rows}\n@@plangraph-daemon\n{probe}").as_bytes())
}

/// An old background row and an interactive one.
fn rows() -> Value {
    json!([{"sessionId": "629df451", "name": "build-0009", "state": "blocked"},
        {"sessionId": "s", "name": "build-0010", "status": "idle"}])
}

/// Without roster and daemon only the background row ends; the interactive one counts as before.
#[test]
fn a_remote_record_without_roster_and_daemon_has_ended() {
    let HostView::Rows(rows) = view(rows(), "1\nnone\n") else {
        panic!("the computer is known");
    };
    assert_eq!(rows[0]["ended_record"], true);
    assert_eq!(rows[1]["ended_record"], Value::Null);
}

/// A running daemon without a roster, a broken roster or a failed probe keep it unknown.
#[test]
fn a_remote_computer_that_cannot_be_judged_stays_unknown() {
    for probe in [
        "0\nnone\n",
        "127\nnone\n",
        "1\nerror\n",
        "1\nfile\n{torn\n",
        "0\nfile\n{}\n",
    ] {
        assert!(
            matches!(view(rows(), probe), HostView::Unverifiable(_)),
            "{probe:?}"
        );
    }
    // No background row needs the roster: the daemon does not matter.
    let interactive = json!([{"sessionId": "s", "name": "n", "status": "idle"}]);
    assert!(matches!(view(interactive, "0\nnone\n"), HostView::Rows(_)));
}

/// A readable roster, or no probe at all, leaves the rows as they are.
#[test]
fn a_remote_answer_with_a_roster_or_without_a_probe_keeps_its_rows() {
    let probe = "0\nfile\n{\"workers\":{}}\n";
    for found in [view(rows(), probe), answer(rows().to_string().as_bytes())] {
        let HostView::Rows(found) = found else {
            panic!("the computer is known");
        };
        assert_eq!(found[0]["ended_record"], Value::Null);
    }
    assert!(matches!(answer(b"[null]"), HostView::Unverifiable(_)));
}

/// The probe of another computer finds the same daemons as the local reading does.
#[test]
fn the_remote_daemon_pattern_finds_what_the_local_reading_finds() {
    let pattern = LIST_COMMAND
        .split_once("pgrep -u \"$(id -u)\" -f '")
        .and_then(|(_, rest)| rest.split_once('\''))
        .map(|(pattern, _)| regex::Regex::new(pattern).unwrap())
        .expect("the probe names its pattern");
    for (line, daemon) in [
        ("claude daemon run", true),
        ("/usr/local/bin/claude daemon run --x", true),
        ("/opt/claude/versions/2.1.0 daemon run", true),
        ("node /lib/claude-code/cli.js daemon run", true),
        ("/usr/bin/node /lib/claude-code/cli.js daemon run", true),
        ("bash -c claude daemon run", false),
        ("sh -c x; claude daemon run", false),
        ("claude daemon runner", false),
        ("claude --resume x", false),
    ] {
        assert_eq!(pattern.is_match(line), daemon, "{line}");
        let dir = tempfile::tempdir().unwrap();
        process(dir.path(), 10, &line.split(' ').collect::<Vec<_>>());
        let local = judge(&dir.path().join("roster.json"), dir.path());
        assert_eq!(matches!(local, Daemon::Silent(_)), daemon, "local {line}");
    }
}

/// A worker that names no process is malformed there as it is here.
#[test]
fn a_remote_roster_with_a_worker_without_a_process_is_malformed() {
    for roster in [r#"{"workers":{"w":{}}}"#, r#"{"workers":{"w":{"pid":0}}}"#] {
        let found = view(rows(), &format!("0\nfile\n{roster}\n"));
        assert!(matches!(found, HostView::Unverifiable(_)), "{roster}");
    }
    let found = view(rows(), "0\nfile\n{\"workers\":{\"w\":{\"pid\":7}}}\n");
    assert!(matches!(found, HostView::Rows(_)));
}
