//! The wrapped command has a deadline, and legacy state moves once without losing a trip.
#![cfg(target_os = "linux")]
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

fn command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_unit-breaker"));
    command
        .args(args)
        .env("HOME", root)
        .env("XDG_STATE_HOME", root.join("state"))
        .env("AUTOOS_ALERT_INBOX", root.join("alerts"));
    command
}
fn run(root: &Path, args: &[&str]) -> Output {
    command(root, args).output().unwrap()
}
fn value(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}
fn legacy(base: &Path, unit: &str, count: u64, updated: &str) -> PathBuf {
    let dir = base.join("autoos/breaker");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{unit}.json"));
    let record = json!({"tripped":true,"alerted":true,"count":count,"sig":"io","updated":updated});
    fs::write(&path, record.to_string()).unwrap();
    path
}
/// A process that exited but was not yet reaped by its new parent runs nothing.
fn alive(pid: &str) -> bool {
    fs::read_to_string(format!("/proc/{}/stat", pid.trim())).is_ok_and(|stat| {
        stat.rsplit_once(") ")
            .is_some_and(|(_, rest)| !rest.starts_with(['Z', 'X']))
    })
}
fn gone(pid: &str) -> bool {
    let end = Instant::now() + Duration::from_secs(5);
    while alive(pid) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    !alive(pid)
}

#[test]
fn breaker_timeout_and_legacy_import() {
    let d = tempfile::tempdir().unwrap();
    let pidfile = d.path().join("grandchild");
    let script = format!("sleep 60 & echo $! > {}; wait", pidfile.display());
    let started = Instant::now();
    let args = ["--unit", "slow.timer", "--timeout-seconds", "1", "--"];
    let out = run(d.path(), &[&args[..], &["/bin/sh", "-c", &script]].concat());
    assert_eq!(out.status.code(), Some(124), "{out:?}");
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(String::from_utf8_lossy(&out.stderr).contains("timed out after 1s"));
    assert!(gone(&fs::read_to_string(&pidfile).unwrap()));
    let record = d.path().join("state/plangraph/breaker/slow.timer.json");
    assert_eq!(value(&record)["count"], 1);

    let d = tempfile::tempdir().unwrap();
    let state = d.path().join("state");
    let old = legacy(&state, "w.timer", 4, "2000-01-01T00:00:00Z");
    fs::write(state.join("autoos/breaker/w.timer.tripped"), "marker").unwrap();
    fs::create_dir(state.join("autoos/breaker/needs-you")).unwrap();
    fs::write(state.join("autoos/breaker/needs-you/w.timer.json"), "{}").unwrap();
    let original = fs::read(&old).unwrap();
    let preview = run(d.path(), &["migrate", "--dry-run"]);
    assert!(preview.status.success(), "{preview:?}");
    assert!(String::from_utf8_lossy(&preview.stdout).contains("records=3"));
    assert!(
        !state.join("plangraph").exists(),
        "a preview writes nothing"
    );
    let out = run(d.path(), &["migrate"]);
    assert!(out.status.success(), "{out:?}");
    let new = state.join("plangraph/breaker");
    assert_eq!(value(&new.join("w.timer.json"))["count"], 4);
    assert!(new.join("w.timer.tripped").is_file());
    assert!(new.join("needs-you/w.timer.json").is_file());
    assert_eq!(value(&new.join(".autoos-imported"))["records"], 3);
    assert_eq!(fs::read(&old).unwrap(), original, "the source is kept");
    let status = run(d.path(), &["status"]);
    assert!(String::from_utf8_lossy(&status.stdout).contains("w.timer state=tripped count=4"));
    assert!(run(d.path(), &["reset", "w.timer"]).status.success());
    assert!(run(d.path(), &["migrate"]).status.success());
    assert!(
        !new.join("w.timer.json").exists(),
        "a repeat import brings no reset record back"
    );
}

#[test]
fn an_out_of_range_timeout_is_refused_without_state() {
    for bad in ["0", "3601", "x", "-1"] {
        let d = tempfile::tempdir().unwrap();
        let args = [
            "--unit",
            "w.timer",
            "--timeout-seconds",
            bad,
            "--",
            "/bin/true",
        ];
        assert_eq!(run(d.path(), &args).status.code(), Some(2), "{bad}");
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 0, "{bad}");
    }
    let d = tempfile::tempdir().unwrap();
    let args = [
        "--unit",
        "w.timer",
        "--timeout-seconds",
        "3600",
        "--threshold",
        "2",
    ];
    let out = run(d.path(), &[&args[..], &["--", "/bin/true"]].concat());
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn a_signal_to_the_wrapper_reaches_the_child_and_leaves_state_alone() {
    let d = tempfile::tempdir().unwrap();
    let script = "echo $$ >&2; echo out; exec sleep 60";
    let args = ["--unit", "w.timer", "--", "/bin/sh", "-c", script];
    let mut wrapper = command(d.path(), &args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The line arrives while the child still runs.
    let mut pid = String::new();
    BufReader::new(wrapper.stderr.take().unwrap())
        .read_line(&mut pid)
        .unwrap();
    assert!(alive(&pid));
    // SAFETY: the wrapper is our own unreaped child.
    assert_eq!(unsafe { libc::kill(wrapper.id() as i32, libc::SIGTERM) }, 0);
    let out = wrapper.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(143), "{out:?}");
    assert_eq!(out.stdout, b"out\n");
    assert!(gone(&pid));
    assert!(!d
        .path()
        .join("state/plangraph/breaker/w.timer.json")
        .exists());
}

#[test]
fn legacy_import_reads_the_home_directory_when_xdg_state_is_elsewhere() {
    let d = tempfile::tempdir().unwrap();
    let home_state = d.path().join(".local/state");
    fs::create_dir_all(home_state.join("autoos/breaker")).unwrap();
    let new = d.path().join("state/plangraph/breaker");
    let empty = run(d.path(), &["migrate"]);
    assert_eq!(empty.status.code(), Some(2), "{empty:?}");
    assert!(String::from_utf8_lossy(&empty.stderr).contains("holds no record"));
    assert!(!new.join(".autoos-imported").exists());
    legacy(&home_state, "w.timer", 5, "2000-01-01T00:00:00Z");
    assert!(run(d.path(), &["migrate"]).status.success());
    assert_eq!(value(&new.join("w.timer.json"))["count"], 5);
}

#[test]
fn a_failed_import_has_no_marker_and_a_retry_takes_the_newer_record() {
    let d = tempfile::tempdir().unwrap();
    let state = d.path().join("state");
    legacy(&state, "a.timer", 2, "2000-01-01T00:00:00Z");
    let broken = state.join("autoos/breaker/b.timer.json");
    fs::write(&broken, "{").unwrap();
    let new = state.join("plangraph/breaker");
    let out = run(d.path(), &["migrate"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(!new.join(".autoos-imported").exists());
    // A partial copy from that attempt, then the legacy record moved on.
    fs::create_dir_all(&new).unwrap();
    let record = fs::read(state.join("autoos/breaker/a.timer.json")).unwrap();
    fs::write(new.join("a.timer.json"), record).unwrap();
    legacy(&state, "a.timer", 3, "2001-01-01T00:00:00Z");
    fs::remove_file(broken).unwrap();
    assert!(run(d.path(), &["migrate"]).status.success());
    assert_eq!(value(&new.join("a.timer.json"))["count"], 3);
}

#[test]
fn a_running_import_and_a_wrapped_command_exclude_each_other() {
    let d = tempfile::tempdir().unwrap();
    let state = d.path().join("state");
    legacy(&state, "w.timer", 1, "2000-01-01T00:00:00Z");
    // A unit lock held by a binary that knows no import lock still stops the import.
    let unit = fs::File::create(state.join("autoos/breaker/w.timer.lock")).unwrap();
    unit.lock().unwrap();
    let out = run(d.path(), &["migrate"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(!state.join("plangraph/breaker/.autoos-imported").exists());
    unit.unlock().unwrap();
    // The namespace move takes the same file through the CLI's atomic lock.
    fs::create_dir_all(state.join("plangraph")).unwrap();
    let import =
        fs::File::create(state.join("plangraph/namespace-migration.plangraph-lock")).unwrap();
    import.lock().unwrap();
    let marker = d.path().join("ran");
    let args = [
        "--unit",
        "w.timer",
        "--",
        "/usr/bin/touch",
        marker.to_str().unwrap(),
    ];
    let out = run(d.path(), &args);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("breaker busy"));
    assert!(!marker.exists());
}
