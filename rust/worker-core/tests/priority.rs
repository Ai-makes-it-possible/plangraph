//! Real child processes prove the priority of fleet work (D-7489). Each launch path is driven at
//! nice 19 and idle I/O, which the test runner's own priority cannot give a child.
#![cfg(target_os = "linux")]

#[path = "../../test_support/parent_priority.rs"]
mod parent_priority;

use parent_priority::start_at_normal_priority;
use pg_worker_core::{
    cargo_pool::{configure_build_command, configure_build_command_at},
    check::{run_check, run_check_scoped_at},
    priority::{self, Class},
    run::group::{Confinement, LaunchSpec, Launcher, RunLimits, SystemLauncher},
    rust_build::BuildMode,
};
use std::{
    io::{BufRead, BufReader, Read},
    process::{Command, Stdio},
    time::Duration,
};

/// Print the shell's own pid and that of a grandchild, then wait for both.
const TREE: &str = "sleep 30 & echo \"$$ $!\"; wait";
const IDLE: libc::c_long = 3 << 13;
const BEST_EFFORT_7: libc::c_long = (2 << 13) | 7;
const LOWEST: Class = Class {
    nice: 19,
    io_idle: true,
};

fn nice_of(pid: u32) -> i32 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let fields = stat.rsplit_once(')').unwrap().1;
    fields.split_whitespace().nth(16).unwrap().parse().unwrap()
}

fn io_of(pid: u32) -> libc::c_long {
    // SAFETY: ioprio_get takes plain integers.
    unsafe { libc::syscall(libc::SYS_ioprio_get, 1, pid) }
}

fn own_nice() -> i32 {
    nice_of(unsafe { libc::syscall(libc::SYS_gettid) } as u32)
}

fn expected_io() -> libc::c_long {
    let current = io_of(0);
    if current == IDLE {
        current
    } else {
        BEST_EFFORT_7
    }
}

/// The score property a unit gets: the work score, and never below this process's own.
fn work_score() -> String {
    let own = std::fs::read_to_string("/proc/self/oom_score_adj").unwrap();
    let own: i32 = own.trim().parse().unwrap();
    format!("OOMScoreAdjust={}", own.max(priority::WORK_OOM_SCORE))
}

/// Read the tree's pids, assert both processes' priorities and stop the tree.
fn assert_tree(output: impl Read, nice: i32, io: libc::c_long) {
    let mut line = String::new();
    BufReader::new(output).read_line(&mut line).unwrap();
    let pids: Vec<u32> = line
        .split_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect();
    assert_eq!(pids.len(), 2, "{line:?}");
    let seen: Vec<_> = pids.iter().map(|&pid| (nice_of(pid), io_of(pid))).collect();
    for &pid in pids.iter().rev() {
        // SAFETY: both processes belong to this test and are still running.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    }
    assert_eq!(seen, [(nice, io), (nice, io)]);
}

/// The production entry of an agent run.
fn run_tree(class: Class, nice: i32, io: libc::c_long) {
    let cwd = tempfile::tempdir().unwrap();
    let args = ["-c".into(), TREE.into()];
    let env = [("PATH".into(), "/usr/bin:/bin".into())];
    let mut run = SystemLauncher
        .launch(
            "pg-priority-test",
            &LaunchSpec {
                program: "sh".as_ref(),
                args: &args,
                cwd: cwd.path(),
                env: &env,
                stdin_piped: false,
            },
            &Confinement::Plain,
            &RunLimits {
                class,
                ..Default::default()
            },
        )
        .unwrap();
    assert_tree(run.child.stdout.take().unwrap(), nice, io);
    run.child.wait().unwrap();
}

/// The production entry of a build.
fn build_tree(class: Class, nice: i32, io: libc::c_long) {
    let target = tempfile::tempdir().unwrap();
    let mut command = Command::new("sh");
    command.args(["-c", TREE]).stdout(Stdio::piped());
    configure_build_command_at(
        &mut command,
        &target.path().join("cargo-target"),
        2,
        None,
        BuildMode::Suite,
        class,
    )
    .unwrap();
    let mut child = command.spawn().unwrap();
    assert_tree(child.stdout.take().unwrap(), nice, io);
    child.wait().unwrap();
}

#[test]
fn a_run_and_its_grandchild_start_in_the_class_of_their_limits() {
    run_tree(LOWEST, 19, IDLE);
}

#[test]
fn a_build_and_its_grandchild_start_in_the_given_class() {
    build_tree(LOWEST, 19, IDLE);
}

#[test]
fn a_card_check_runs_in_the_given_class() {
    let dir = tempfile::tempdir().unwrap();
    let result = run_check_scoped_at(
        LOWEST,
        "cut -d' ' -f19 /proc/self/stat; ionice -p $$",
        dir.path(),
        Duration::from_secs(20),
        5,
        None,
        &|| false,
    )
    .unwrap();
    assert_eq!(result.tail.trim(), "19\nidle");
}

/// The agent door, as the supervisor uses it: no class is given.
#[test]
fn the_agent_door_starts_at_nice_10_and_best_effort_7() {
    std::thread::spawn(|| {
        if start_at_normal_priority("the_agent_door_starts_at_nice_10_and_best_effort_7") {
            run_tree(RunLimits::default().class, 10, BEST_EFFORT_7);
        }
    })
    .join()
    .unwrap();
}

/// The build doors production calls: the cargo pool's command and a card check.
#[test]
fn the_build_doors_start_at_nice_15_and_best_effort_7() {
    std::thread::spawn(|| {
        if !start_at_normal_priority("the_build_doors_start_at_nice_15_and_best_effort_7") {
            return;
        }
        let target = tempfile::tempdir().unwrap();
        let mut command = Command::new("sh");
        command.args(["-c", TREE]).stdout(Stdio::piped());
        configure_build_command(
            &mut command,
            &target.path().join("cargo-target"),
            2,
            None,
            BuildMode::Suite,
        )
        .unwrap();
        let mut child = command.spawn().unwrap();
        assert_tree(child.stdout.take().unwrap(), 15, BEST_EFFORT_7);
        child.wait().unwrap();
        let check = run_check(
            "cut -d' ' -f19 /proc/self/stat; ionice -p $$",
            target.path(),
            Duration::from_secs(20),
            5,
        )
        .unwrap();
        assert_eq!(check.tail.trim(), "15\nbest-effort: prio 7");
    })
    .join()
    .unwrap();
}

#[test]
fn production_passes_the_agent_and_build_classes() {
    let pinned = |nice| Class {
        nice,
        io_idle: false,
    };
    assert_eq!(Class::AGENT, pinned(10));
    assert_eq!(Class::BUILD, pinned(15));
    assert_eq!(RunLimits::default().class, Class::AGENT);
}

/// Nice and I/O class belong to a thread and only drop, so each lowered parent has its own thread.
#[test]
fn a_parent_already_lower_keeps_its_priority() {
    std::thread::spawn(|| {
        // SAFETY: both calls change only this thread's own priority.
        unsafe {
            assert_eq!(libc::setpriority(libc::PRIO_PROCESS, 0, 19), 0);
            assert_eq!(libc::syscall(libc::SYS_ioprio_set, 1, 0, IDLE), 0);
        }
        run_tree(Class::AGENT, 19, IDLE);
        build_tree(Class::BUILD, 19, IDLE);
        assert_eq!(
            priority::unit_properties(Class::BUILD),
            [
                "-p",
                "Nice=19",
                "-p",
                "IOSchedulingClass=idle",
                "-p",
                "IOSchedulingPriority=7",
                "-p",
                work_score().as_str(),
                "--slice=agent-runs.slice"
            ]
        );
    })
    .join()
    .unwrap();
}

#[test]
fn entering_a_class_is_inherited_and_a_unit_names_it() {
    std::thread::spawn(|| {
        assert_eq!(
            priority::unit_properties(LOWEST),
            [
                "-p",
                "Nice=19",
                "-p",
                "IOSchedulingClass=idle",
                "-p",
                "IOSchedulingPriority=7",
                "-p",
                work_score().as_str(),
                "--slice=agent-runs.slice"
            ]
        );
        let (nice, io) = (own_nice().max(10), expected_io());
        let properties = priority::unit_properties(Class::AGENT);
        assert_eq!(properties[1], format!("Nice={nice}"));
        assert_eq!(io == IDLE, properties[3] == "IOSchedulingClass=idle");
        priority::enter(LOWEST);
        let mut command = Command::new("sh");
        command.args(["-c", TREE]).stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        assert_tree(child.stdout.take().unwrap(), 19, IDLE);
        child.wait().unwrap();
    })
    .join()
    .unwrap();
}
