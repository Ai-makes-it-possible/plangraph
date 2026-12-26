//! The fixture's one wait: a condition with a limit, ended early by a run that no longer runs.
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    thread,
    time::{Duration, Instant},
};

/// A loaded runner needs longer than a few seconds to start a worktree and its processes.
const LIMIT: Duration = Duration::from_secs(60);
const REQUEST: &str = "FIXTURE_WAIT_REQUEST";

/// The command the fixture script runs for one wait, as a JSON argument list.
pub fn command() -> String {
    json!([
        std::env::current_exe().unwrap(),
        "wait_fixture::native_writer_wait_child",
        "--exact",
        "--nocapture"
    ])
    .to_string()
}

/// Run by the fixture script: one wait, described in the environment.
#[test]
fn native_writer_wait_child() {
    let Ok(request) = std::env::var(REQUEST) else {
        return;
    };
    if let Err(failure) = wait(&serde_json::from_str(&request).unwrap(), LIMIT) {
        panic!("{failure}");
    }
}

/// Wait for `file` to exist or for process `pid` to end. With `running`, the wait also ends as
/// soon as `record` names another status. A failure shows the elapsed time and the record.
fn wait(request: &Value, limit: Duration) -> Result<(), String> {
    let file = request["file"].as_str().map(PathBuf::from);
    let pid = request["pid"].as_u64();
    let record = request["record"].as_str().map(PathBuf::from);
    let running = request["running"] == true;
    let ready = || match (&file, pid) {
        (Some(file), None) => file.exists(),
        (None, Some(pid)) => ended(pid),
        _ => false,
    };
    let text = || {
        record.as_ref().map_or_else(String::new, |path| {
            fs::read_to_string(path).unwrap_or_else(|error| format!("unreadable: {error}"))
        })
    };
    let started = Instant::now();
    loop {
        // The record is read first: what the run wrote before it ended is then visible.
        let row: Option<Value> = serde_json::from_str(&text()).ok();
        if ready() {
            return Ok(());
        }
        let status = row.as_ref().and_then(|row| row["status"].as_str());
        let over = running && status.is_some_and(|status| status != "running");
        if over || started.elapsed() >= limit {
            let cause = if over {
                "the run is no longer running"
            } else {
                "the limit passed"
            };
            return Err(format!(
                "wait for {request} failed after {:.1} s: {cause}; run record: {}",
                started.elapsed().as_secs_f64(),
                text()
            ));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// A process is over when it is gone or a zombie; a `ps` that cannot run proves neither.
fn ended(pid: u64) -> bool {
    Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .is_ok_and(|out| {
            let stat = String::from_utf8_lossy(&out.stdout);
            let stat = stat.trim();
            stat.starts_with('Z') || (stat.is_empty() && out.status.code() == Some(1))
        })
}

#[test]
fn native_writer_wait_fails_at_once_when_the_run_ends_before_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("record.json");
    fs::write(&record, r#"{"run_id":"run-fixture","status":"failed"}"#).unwrap();
    let request = json!({"file":dir.path().join("hold.pid"), "record":record, "running":true});
    let started = Instant::now();
    let failure = wait(&request, LIMIT).unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(5), "{failure}");
    assert!(
        failure.contains("the run is no longer running"),
        "{failure}"
    );
    assert!(failure.contains(r#""run_id":"run-fixture""#), "{failure}");
    assert!(failure.contains(" s: "), "{failure}");
}

/// The script's command runs the child test: a name that selects nothing would pass in silence.
#[test]
fn native_writer_wait_command_fails_the_script_with_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("record.json");
    fs::write(&record, r#"{"run_id":"run-fixture","status":"completed"}"#).unwrap();
    let request = json!({"file":dir.path().join("hold.pid"), "record":record, "running":true});
    let argv: Vec<String> = serde_json::from_str(&command()).unwrap();
    let out = Command::new(&argv[0])
        .args(&argv[1..])
        .env(REQUEST, request.to_string())
        .output()
        .unwrap();
    let shown = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{shown}");
    assert!(shown.contains(r#""run_id":"run-fixture""#), "{shown}");
}

#[test]
fn native_writer_wait_keeps_waiting_while_the_run_runs_and_stops_at_its_limit() {
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("record.json");
    fs::write(&record, r#"{"status":"running"}"#).unwrap();
    let file = dir.path().join("hold.pid");
    let request = json!({"file":file, "record":record, "running":true});
    let failure = wait(&request, Duration::from_millis(50)).unwrap_err();
    assert!(failure.contains("the limit passed"), "{failure}");
    let late = file.clone();
    let writer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        fs::write(late, "1 2").unwrap();
    });
    wait(&request, LIMIT).unwrap();
    writer.join().unwrap();
}

#[test]
fn native_writer_wait_sees_a_process_end() {
    let mut child = Command::new("sleep").arg("60").spawn().unwrap();
    let request = json!({"pid":child.id()});
    assert!(wait(&request, Duration::from_millis(50)).is_err());
    child.kill().unwrap();
    // Not yet waited for: a zombie counts as ended.
    wait(&request, LIMIT).unwrap();
    child.wait().unwrap();
    wait(&request, LIMIT).unwrap();
}
