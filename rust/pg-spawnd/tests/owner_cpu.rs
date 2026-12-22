//! `host owner-cpu` through the built binary. Its `/proc` is an empty fixture, so no test run
//! changes the affinity of any real thread.
#![cfg(target_os = "linux")]

use std::{
    os::unix::net::UnixDatagram,
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

fn command(root: &Path, mode: &str, args: &[&str]) -> Command {
    for directory in ["proc", "run"] {
        std::fs::create_dir_all(root.join(directory)).unwrap();
    }
    let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    command
        .args(["host", "owner-cpu"])
        .args(args)
        .env("PG_OWNER_CPU", mode)
        .env("PG_OWNER_CPU_PROC", root.join("proc"))
        .env("PG_OWNER_CPU_RUNTIME_DIR", root.join("run"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env_remove("NOTIFY_SOCKET");
    command
}

fn run(root: &Path, mode: &str, action: &str) -> String {
    let output = command(root, mode, &[action]).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn status(root: &Path) -> serde_json::Value {
    serde_json::from_str(&run(root, "observe", "status")).unwrap()
}

/// A running watcher and the service manager's side of its notify socket.
struct Watch {
    child: Child,
    socket: UnixDatagram,
}

impl Watch {
    fn start(root: &Path, mode: &str, probe: &str) -> Self {
        let path = root.join("notify");
        let _ = std::fs::remove_file(&path);
        let socket = UnixDatagram::bind(&path).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let child = command(root, mode, &["watch"])
            .env("NOTIFY_SOCKET", &path)
            .env("PG_OWNER_CPU_PROBE", probe)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let watch = Self { child, socket };
        assert_eq!(watch.receive(), "READY=1");
        assert_eq!(watch.receive(), "WATCHDOG=1");
        watch
    }

    fn receive(&self) -> String {
        let mut buffer = [0; 64];
        let length = self.socket.recv(&mut buffer).expect("a notification");
        String::from_utf8_lossy(&buffer[..length]).into_owned()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn observe_notifies_records_probe_readings_and_publishes_no_budget() {
    let root = tempfile::tempdir().unwrap();
    // `echo` prints the probe's own arguments, which are not a sample.
    let watch = Watch::start(root.path(), "observe", "/bin/echo");
    for _ in 0..60 {
        if status(root.path())["record"]["invalid"].as_u64() > Some(0) {
            break;
        }
        watch.receive();
    }
    let shown = status(root.path());
    assert!(shown["record"]["invalid"].as_u64() > Some(0), "{shown}");
    assert_eq!(shown["record"]["mode"], "observe");
    assert_eq!(shown["condition_met"], false);
    assert!(shown["budget"].is_null(), "{shown}");
}

#[test]
fn enforce_publishes_and_the_off_restart_withdraws_the_budget() {
    let root = tempfile::tempdir().unwrap();
    let budget = root.path().join("run/plangraph-cpu-budget.json");
    drop(Watch::start(root.path(), "enforce", "/bin/false"));
    let shown = status(root.path());
    assert_eq!(shown["budget"]["state"], "PRESENT", "{shown}");
    assert!(shown["budget"]["cores"].as_u64().is_some_and(|n| n <= 6));

    let line = run(root.path(), "off", "failsafe");
    assert!(line.contains("status=skipped mode=off"), "{line}");
    let line = run(root.path(), "enforce", "failsafe");
    assert!(line.contains("failsafe threads=0"), "{line}");
    assert!(budget.exists());

    let watch = Watch::start(root.path(), "off", "/bin/false");
    assert!(!budget.exists());
    assert_eq!(status(root.path())["record"]["mode"], "off");
    drop(watch);
    assert!(run(root.path(), "off", "release").contains("release threads=0"));
}

#[test]
fn unknown_modes_and_actions_are_refused_by_name() {
    let root = tempfile::tempdir().unwrap();
    for (mode, args, expected) in [
        ("on", vec!["watch"], "PG_OWNER_CPU must be"),
        (
            "observe",
            vec![],
            "owner-cpu <watch|status|failsafe|release>",
        ),
        ("observe", vec!["stop"], "owner-cpu <watch|status"),
    ] {
        let output = command(root.path(), mode, &args).output().unwrap();
        assert!(!output.status.success(), "{output:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains(expected), "{error}");
    }
}
