//! Real child processes prove the priority of fleet work (D-7489).
#![cfg(target_os = "linux")]

use pg_worker_core::{
    cargo_pool::configure_build_command,
    check::run_check,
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
const IDLE: libc::c_long = 3;
const BEST_EFFORT_7: libc::c_long = (2 << 13) | 7;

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
    if current >> 13 == IDLE {
        current
    } else {
        BEST_EFFORT_7
    }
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
fn run_tree(nice: i32, io: libc::c_long) {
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
            &RunLimits::default(),
        )
        .unwrap();
    assert_tree(run.child.stdout.take().unwrap(), nice, io);
    run.child.wait().unwrap();
}

/// The production entry of a build.
fn build_tree(nice: i32, io: libc::c_long) {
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
    assert_tree(child.stdout.take().unwrap(), nice, io);
    child.wait().unwrap();
}

#[test]
fn a_run_and_its_grandchild_start_at_agent_priority() {
    run_tree(own_nice().max(10), expected_io());
}

#[test]
fn a_build_and_its_grandchild_start_at_build_priority() {
    build_tree(own_nice().max(15), expected_io());
}

#[test]
fn a_card_check_runs_at_build_priority() {
    let dir = tempfile::tempdir().unwrap();
    let result = run_check(
        "sleep 0.1 && cut -d' ' -f19 /proc/self/stat",
        dir.path(),
        Duration::from_secs(20),
        5,
    )
    .unwrap();
    assert_eq!(result.tail.trim(), own_nice().max(15).to_string());
}

/// Nice and I/O class belong to a thread and only drop, so each lowered parent has its own thread.
#[test]
fn a_parent_already_lower_keeps_its_priority() {
    std::thread::spawn(|| {
        // SAFETY: both calls change only this thread's own priority.
        unsafe {
            assert_eq!(libc::setpriority(libc::PRIO_PROCESS, 0, 19), 0);
            assert_eq!(libc::syscall(libc::SYS_ioprio_set, 1, 0, IDLE << 13), 0);
        }
        let idle = io_of(0);
        run_tree(19, idle);
        build_tree(19, idle);
        assert_eq!(
            priority::unit_properties(Class::Build),
            [
                priority::unit_property("Nice", 19),
                priority::unit_property("IOSchedulingClass", "idle"),
                priority::unit_property("IOSchedulingPriority", 7)
            ]
        );
    })
    .join()
    .unwrap();
}

#[test]
fn entering_a_class_is_inherited_and_a_unit_names_it() {
    std::thread::spawn(|| {
        let expected = (own_nice().max(10), expected_io());
        priority::enter(Class::Agent);
        let mut command = Command::new("sh");
        command.args(["-c", TREE]).stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        assert_tree(child.stdout.take().unwrap(), expected.0, expected.1);
        child.wait().unwrap();
        assert_eq!(
            priority::unit_properties(Class::Agent)[0],
            priority::unit_property("Nice", expected.0)
        );
    })
    .join()
    .unwrap();
}
