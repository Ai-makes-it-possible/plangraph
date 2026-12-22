use super::{evaluate, Context, Observation};
use crate::oversight::{
    config,
    probe::{Probe, SystemProbe},
    probe_fake::FakeProbe,
};
use pg_worker_core::priority::{self, Class};
use serde_json::{json, Value};
use std::{collections::BTreeMap, ffi::c_long};

const PS: &str = "ps -eo pid=,ppid=,ni=,comm=";
/// Raw I/O priorities: never set, best-effort level 7 and idle.
const UNSET: c_long = 0;
const LOWERED: c_long = (2 << 13) | 7;
const IDLE: c_long = 3 << 13;

/// A spawner state folder with records, and the processes and I/O priorities of a host.
struct Host {
    state: tempfile::TempDir,
    probe: FakeProbe,
    rows: String,
}

impl Host {
    fn new() -> Self {
        Self {
            state: tempfile::tempdir().unwrap(),
            probe: FakeProbe::default(),
            rows: String::new(),
        }
    }

    fn record(&self, id: &str, record: &str) {
        let dir = self.state.path().join("runs").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("record.json"), record).unwrap();
    }

    /// Add a live process whose start time is its pid times 100.
    fn process(&mut self, pid: u32, parent: u32, nice: i32, io: c_long, command: &str) {
        self.rows
            .push_str(&format!("{pid} {parent} {nice} {command}\n"));
        let fields = format!("S {parent} 1 1 0 {} {}", "0 ".repeat(14), pid * 100);
        let stat = format!("{pid} ({command}) {fields}");
        self.probe.file(format!("/proc/{pid}/stat"), 1, 0, stat);
        self.probe.io.insert(pid, io);
    }

    fn observe(&mut self) -> Observation {
        self.probe
            .commands
            .insert(PS.into(), (0, self.rows.clone()));
        let env = BTreeMap::from([(
            "PLANGRAPH_SPAWN_STATE".to_owned(),
            self.state.path().to_str().unwrap().to_owned(),
        )]);
        let check = config::Check::test(super::ID, 300);
        evaluate(&Context {
            check: &check,
            config: &config::Config::parse(config::BUILTIN).unwrap(),
            probe: &self.probe,
            env: &env,
            home: self.state.path(),
            host: "fixture",
            roles: &Default::default(),
            prior: Value::Null,
            now: 100,
            heartbeat_age: None,
        })
        .unwrap()
    }
}

/// A running spawner record whose process started as [`Host::process`] says.
fn spawned(id: &str, pid: u32) -> String {
    json!({"run_id": id, "status": "running", "pid": pid, "pid_start": pid * 100}).to_string()
}

/// A running external record of a hand run or a review started by hand.
fn external(id: &str, kind: &str, owner: u32, child: u32) -> String {
    json!({"run_id": id, "run_kind": kind, "status": "running", "role": "review",
        "external_owner": {"pid": owner, "start": owner * 100},
        "external_child": {"pid": child, "start": child * 100}})
    .to_string()
}

fn found(observation: &Observation) -> Vec<(&str, &str)> {
    observation
        .signals
        .iter()
        .map(|signal| (signal.subject.as_str(), signal.summary.as_str()))
        .collect()
}

#[test]
fn a_running_run_is_reported_with_its_run_id_for_itself_and_its_descendants() {
    let mut host = Host::new();
    host.record("run-a", &spawned("run-a", 11));
    host.record("run-b", &external("run-b", "external-harness", 20, 21));
    host.record("run-c", &spawned("run-c", 31));
    host.process(11, 1, 0, UNSET, "node");
    host.process(12, 11, 15, LOWERED, "rustc");
    host.process(13, 12, 0, LOWERED, "cargo");
    host.process(20, 1, 0, UNSET, "pg-spawnd");
    host.process(21, 20, 0, UNSET, "python3");
    // Nice alone is not enough: the I/O priority was never set.
    host.process(31, 1, 10, UNSET, "codex");
    let observation = host.observe();
    assert!(observation.complete);
    let mut signals = found(&observation);
    signals.sort();
    assert_eq!(
        signals,
        [
            (
                "run-a",
                "run run-a stands above agent priority: node (pid 11, nice 0, io none 0), \
                 cargo (pid 13, nice 0, io best-effort 7)"
            ),
            (
                "run-b",
                "run run-b stands above agent priority: python3 (pid 21, nice 0, io none 0)"
            ),
            (
                "run-c",
                "run run-c stands above agent priority: codex (pid 31, nice 10, io none 0)"
            ),
        ]
    );
}

#[test]
fn lowered_runs_ended_records_reused_pids_and_processes_without_a_record_are_silent() {
    let mut host = Host::new();
    host.record("run-a", &spawned("run-a", 11));
    host.process(11, 1, 10, LOWERED, "node");
    host.process(12, 11, 19, IDLE, "cargo");
    let ended =
        json!({"run_id": "run-b", "status": "completed", "pid": 21, "pid_start": 2100}).to_string();
    host.record("run-b", &ended);
    host.process(21, 1, 0, UNSET, "codex");
    let reused =
        json!({"run_id": "run-c", "status": "running", "pid": 31, "pid_start": 7}).to_string();
    host.record("run-c", &reused);
    host.process(31, 1, 0, UNSET, "bash");
    host.record("run-d", &external("run-d", "fleet-session", 40, 41));
    host.process(41, 1, 0, UNSET, "claude");
    // The keeper, the daemon and a build by hand have no run record.
    host.process(51, 1, 0, UNSET, "plangraph");
    host.process(52, 1, 0, UNSET, "pg-spawnd");
    host.process(53, 1, 0, UNSET, "cargo");
    let observation = host.observe();
    assert!(observation.complete);
    assert_eq!(found(&observation), []);
}

#[test]
fn an_unreadable_record_leaves_the_check_incomplete() {
    let mut host = Host::new();
    host.record("run-a", "{");
    let observation = host.observe();
    assert!(!observation.complete);
    assert!(observation.blind.is_some());
}

#[test]
fn the_system_probe_reads_the_io_priority_of_another_process() {
    let mut command = std::process::Command::new("sleep");
    command.arg("30");
    priority::apply(
        &mut command,
        Class {
            nice: 19,
            io_idle: true,
        },
    );
    let mut child = command.spawn().unwrap();
    let probe = SystemProbe {
        env: BTreeMap::new(),
    };
    let io = probe.io_priority(child.id());
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(io, Some(IDLE));
}
