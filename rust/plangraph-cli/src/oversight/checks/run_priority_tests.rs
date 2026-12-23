use super::{evaluate, Context, Observation};
use crate::oversight::{
    config,
    probe::{Probe, SystemProbe},
    probe_fake::FakeProbe,
};
use pg_worker_core::priority::{self, Class};
use serde_json::{json, Value};
use std::{collections::BTreeMap, ffi::c_long, path::Path};

#[path = "run_priority_reading_tests.rs"]
mod reading;

const PS: &str = "ps -eo pid=,ppid=";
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
        self.rows.push_str(&format!("{pid} {parent}\n"));
        self.stat(pid, parent, nice, pid * 100, command);
        self.probe.io.insert(pid, io);
    }

    /// Write the stat line of `pid` as the process now holding it.
    fn stat(&mut self, pid: u32, parent: u32, nice: i32, start: u32, command: &str) {
        self.line(pid, parent, nice, start, command, libc::SCHED_OTHER);
    }

    /// Fields 1 to 41 of a stat line, the last one the scheduling policy.
    fn line(&mut self, pid: u32, parent: u32, nice: i32, start: u32, command: &str, policy: i32) {
        let (before, after) = ("0 ".repeat(14), "0 ".repeat(18));
        let line =
            format!("{pid} ({command}) S {parent} {before}{nice} 0 0 {start} {after}{policy}");
        self.probe.file(format!("/proc/{pid}/stat"), 1, 0, line);
    }

    /// A running record of `run` whose leader is `pid` and whose cgroup is at `group`.
    fn grouped(&self, run: &str, pid: u32, group: &Path) {
        let record = json!({"run_id": run, "status": "running", "pid": pid,
            "pid_start": pid * 100, "proc": {"group": group}});
        self.record(run, &record.to_string());
    }

    fn observe(&mut self) -> Observation {
        self.probe
            .commands
            .insert(PS.into(), (0, self.rows.clone()));
        self.observe_with(&self.probe)
    }

    fn observe_with(&self, probe: &dyn Probe) -> Observation {
        let env = BTreeMap::from([(
            "PLANGRAPH_SPAWN_STATE".to_owned(),
            self.state.path().to_str().unwrap().to_owned(),
        )]);
        let check = config::Check::test(super::ID, 300);
        evaluate(&Context {
            check: &check,
            config: &config::Config::parse(config::BUILTIN).unwrap(),
            probe,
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
fn a_realtime_or_deadline_task_is_above_agent_priority_whatever_its_nice_value() {
    let mut host = Host::new();
    host.record("run-a", &spawned("run-a", 11));
    host.process(11, 1, 10, LOWERED, "node");
    for (pid, command, policy) in [
        (12, "fifo", libc::SCHED_FIFO),
        (13, "rr", libc::SCHED_RR),
        (14, "deadline", libc::SCHED_DEADLINE),
        (15, "batch", libc::SCHED_BATCH),
    ] {
        host.process(pid, 11, 10, LOWERED, command);
        host.line(pid, 11, 10, pid * 100, command, policy);
    }
    assert_eq!(
        found(&host.observe()),
        [(
            "run-a",
            "run run-a stands above agent priority: fifo (pid 12, nice -20, io best-effort 7), \
             rr (pid 13, nice -20, io best-effort 7), \
             deadline (pid 14, nice -20, io best-effort 7)"
        )]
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
fn the_members_of_a_recorded_cgroup_are_seen_after_their_parent_ended() {
    let mut host = Host::new();
    let group = tempfile::tempdir().unwrap();
    std::fs::create_dir(group.path().join("nested")).unwrap();
    std::fs::write(group.path().join("cgroup.procs"), "11\n13\n15\n").unwrap();
    std::fs::write(group.path().join("nested/cgroup.procs"), "14\n").unwrap();
    let record = json!({"run_id": "run-a", "status": "running", "pid": 11, "pid_start": 1100,
        "proc": {"group": group.path()}});
    host.record("run-a", &record.to_string());
    host.process(11, 1, 10, LOWERED, "claude");
    // Its parent 12 ended: 13 now belongs to init, and only the cgroup still names it.
    host.process(13, 1, 0, UNSET, "node");
    host.process(14, 1, 0, UNSET, "cargo");
    // 15 ended after the cgroup was listed; 16 left the group.
    host.process(16, 11, 0, UNSET, "watcher");
    let observation = host.observe();
    assert!(observation.complete);
    assert_eq!(
        found(&observation),
        [(
            "run-a",
            "run run-a stands above agent priority: node (pid 13, nice 0, io none 0), \
             cargo (pid 14, nice 0, io none 0)"
        )]
    );
}

#[test]
fn an_unread_io_priority_or_record_neither_raises_nor_clears_a_finding() {
    let mut host = Host::new();
    host.record("run-a", &spawned("run-a", 11));
    host.record("run-b", &spawned("run-b", 21));
    host.process(11, 1, 10, LOWERED, "node");
    host.process(21, 1, 0, UNSET, "codex");
    host.probe.io.remove(&11);
    let observation = host.observe();
    assert!(!observation.complete);
    assert_eq!(found(&observation), []);
    assert_eq!(
        observation.blind.as_deref(),
        Some("I/O priority of run run-a not read")
    );

    // The same process, ended between the listing and the read, is left out.
    host.process(12, 11, 0, UNSET, "cargo");
    host.probe.io.remove(&12);
    host.probe
        .files
        .remove(std::path::Path::new("/proc/12/stat"));
    host.probe.io.insert(11, LOWERED);
    let observation = host.observe();
    assert!(observation.complete);
    assert_eq!(found(&observation).len(), 1);

    host.record("run-c", "{");
    let observation = host.observe();
    assert!(!observation.complete);
    assert_eq!(found(&observation), []);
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
