//! A coordinator for `pg-spawnd worker-liveness` with fake SSH and delivery programs.

use super::binary;
use serde_json::{json, Value};
use std::{
    fs,
    process::{Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

/// A coordinator with one SSH worker whose fake host runs `probe` for the reachability call and
/// `daemon` for the readiness call.
pub struct Watch {
    pub root: tempfile::TempDir,
}

impl Watch {
    pub fn new(workers: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        for dir in ["plangraph", "state/watchdog/outbox", "bin"] {
            fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        let state = root.path().join("state");
        let host = |id: &str, transport: &str| {
            json!({
                "id":id,"aliases":[],"transport":transport,"os":"linux",
                "state_dir":state,"session_mb":1,"roles":["implement"],
                "caps":{"max_runs":2,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1},
                "warmup":{"warmup_s":1,"ramp_mb":{"implement":1}},
                "repos":{}
            })
        };
        let hosts: Vec<_> = std::iter::once(host("observer", "local"))
            .chain(workers.iter().map(|id| host(id, "ssh")))
            .collect();
        fs::write(
            root.path().join("plangraph/hosts.json"),
            json!({"version":1,"self":"observer","hosts":hosts}).to_string(),
        )
        .unwrap();
        for (program, body) in [
            (
                "ssh",
                "case \"$*\" in\n*'pg-spawnd ready --receipt') . \"$FIXTURE_ROOT/daemon\";;\n*'exit 0') . \"$FIXTURE_ROOT/probe\";;\nesac\n",
            ),
            ("tailscale", "exit 0\n"),
            (
                "plangraph",
                "printf '%s\\n' \"${2##*/}\" >> \"$FIXTURE_ROOT/delivered\"\nexit 1\n",
            ),
        ] {
            pg_worker_core::executable_test_support::write_private_executable(
                root.path().join("bin").join(program),
                format!("#!/bin/sh\n{body}"),
            );
        }
        fs::write(root.path().join("probe"), "").unwrap();
        fs::write(root.path().join("daemon"), "").unwrap();
        Self { root }
    }

    pub fn run(&self, args: &[&str]) -> ExitStatus {
        self.report(args).0
    }

    /// Run one tick under a deadline; returns its status and what it wrote to stderr.
    pub fn report(&self, args: &[&str]) -> (ExitStatus, String) {
        let root = self.root.path();
        let mut child = Command::new(binary::spawnd())
            .arg("worker-liveness")
            .args(args)
            .env("PLANGRAPH_SPAWN_STATE", root.join("state"))
            .env("XDG_CONFIG_HOME", root)
            .env("FIXTURE_ROOT", root)
            .env("PATH", root.join("bin"))
            .stdout(Stdio::null())
            .stderr(fs::File::create(root.join("stderr")).unwrap())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                return (status, fs::read_to_string(root.join("stderr")).unwrap());
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                panic!("the tick ran past its deadline");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// One tick whose readiness call runs `daemon`; returns every queued alert.
    pub fn tick(&self, daemon: &str) -> Vec<Value> {
        fs::write(self.root.path().join("daemon"), daemon).unwrap();
        let status = self.run(&[]);
        assert!(status.success(), "{status}");
        let mut events: Vec<Value> = fs::read_dir(self.root.path().join("state/watchdog/outbox"))
            .unwrap()
            .map(|entry| serde_json::from_slice(&fs::read(entry.unwrap().path()).unwrap()).unwrap())
            .collect();
        events.sort_by_key(|event| event["sequence"].as_u64());
        events
    }
}
