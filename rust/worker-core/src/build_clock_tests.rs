use super::{build_folders, run};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

const SECOND: Duration = Duration::from_secs(1);
const FAR: Duration = Duration::from_secs(120);

/// A build that keeps printing is not cut off when it runs longer than the idle limit.
#[test]
fn a_build_that_keeps_printing_runs_past_the_idle_limit() {
    let mut command = shell("for i in 1 2 3 4 5 6 7 8 9 10; do echo step $i; sleep 0.4; done");
    let output = run(&mut command, SECOND, FAR).unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("step 10"));
}

/// A build that prints nothing but keeps a processor busy is still making progress.
#[cfg(target_os = "linux")]
#[test]
fn a_silent_build_that_computes_is_not_cut_off() {
    let mut command =
        shell("end=$(( $(date +%s) + 4 )); while [ $(date +%s) -lt $end ]; do :; done; echo done");
    let output = run(&mut command, SECOND, FAR).unwrap();
    assert!(String::from_utf8_lossy(&output.stdout).contains("done"));
}

/// A build that stands still is stopped after the idle limit, far before the hard end.
#[test]
fn a_build_that_stands_still_is_stopped_at_the_idle_limit() {
    let started = Instant::now();
    let error = run(&mut shell("sleep 60"), SECOND, FAR).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TimedOut);
    assert!(error.to_string().contains("command timed out"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// A build that never ends is stopped at the hard limit, even while it prints.
#[test]
fn a_build_that_prints_for_ever_is_stopped_at_the_hard_limit() {
    let started = Instant::now();
    let mut command = shell("while true; do echo busy; sleep 0.2; done");
    let error = run(&mut command, FAR, Duration::from_secs(2)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TimedOut);
    assert!(error.to_string().contains("build limit"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// The exit status and both streams come back as they were written.
#[test]
fn a_failed_build_returns_its_status_and_both_streams() {
    let output = run(&mut shell("echo out; echo err >&2; exit 3"), SECOND, FAR).unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output.stdout, b"out\n");
    assert_eq!(output.stderr, b"err\n");
}

/// A compiler that works outside the group, under the build's target, keeps a silent build alive.
#[cfg(target_os = "linux")]
#[test]
fn a_compiler_outside_the_group_for_this_target_is_progress() {
    let target = tempfile::tempdir().unwrap();
    let mut outside = compiler_outside(&target.path().join("deps"), 7);
    let mut command = shell("sleep 4; echo done");
    command.env("CARGO_TARGET_DIR", target.path());
    let result = run(&mut command, SECOND, FAR);
    let _ = outside.kill();
    let _ = outside.wait();
    assert!(String::from_utf8_lossy(&result.unwrap().stdout).contains("done"));
}

/// A compiler that writes elsewhere is another build's work and gives no progress here.
#[cfg(target_os = "linux")]
#[test]
fn a_compiler_outside_the_group_for_another_target_is_not_progress() {
    let target = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let mut outside = compiler_outside(&other.path().join("deps"), 7);
    let mut command = shell("sleep 30");
    command.env("CARGO_TARGET_DIR", target.path());
    let started = Instant::now();
    let error = run(&mut command, SECOND, FAR).unwrap_err();
    let waited = started.elapsed();
    let _ = outside.kill();
    let _ = outside.wait();
    assert_eq!(error.kind(), ErrorKind::TimedOut);
    // The other compiler computes for seven seconds: had it counted, the build would live that long.
    assert!(waited < Duration::from_secs(6), "{waited:?}");
}

/// A build stopped at its limit ends what its own group started; a compiler of another group
/// that writes to the same folder is another build's and is left alone.
#[cfg(target_os = "linux")]
#[test]
fn a_timeout_ends_the_own_group_and_leaves_another_group_alone() {
    let target = tempfile::tempdir().unwrap();
    let pid_file = target.path().join("child-pid");
    let mut other = compiler_outside(&target.path().join("deps"), 60);
    let script = format!("sleep 600 & echo $! > {}; sleep 30", pid_file.display());
    let mut command = shell(&script);
    command.env("CARGO_TARGET_DIR", target.path());
    // The limit is far enough for the shell to start under a heavy load.
    let error = run(&mut command, FAR, SECOND * 8).unwrap_err();
    let other_runs = other.try_wait().unwrap().is_none();
    let _ = other.kill();
    let _ = other.wait();
    assert_eq!(error.kind(), ErrorKind::TimedOut);
    assert!(other_runs, "the compiler of another group was ended");
    let pid = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .to_owned();
    // A signal is delivered a moment after it is sent: wait for the state, not for a time.
    let gone = || {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |text| {
            text.rsplit_once(") ").is_some_and(|r| r.1.starts_with('Z'))
        })
    };
    let until = Instant::now() + Duration::from_secs(60);
    while !gone() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    let ended = gone();
    // The child lives for ten minutes: a child left running is cleaned up here, not waited for.
    let _ = Command::new("kill").args(["-9", &pid]).status();
    assert!(ended, "the child {pid} of the group still runs");
}

/// The separate build folder counts like the target, and a relative folder is taken from the
/// command's own working folder even when that is relative itself.
#[cfg(target_os = "linux")]
#[test]
fn the_build_folder_and_relative_folders_name_the_compiler_output() {
    let folder = tempfile::tempdir().unwrap();
    let build = folder.path().join("build");
    let mut outside = compiler_outside(&build.join("deps"), 7);
    let mut command = shell("sleep 4; echo done");
    command.env("CARGO_BUILD_BUILD_DIR", &build);
    let result = run(&mut command, SECOND, FAR);
    let _ = outside.kill();
    let _ = outside.wait();
    assert!(String::from_utf8_lossy(&result.unwrap().stdout).contains("done"));
    let mut relative = Command::new("true");
    relative
        .current_dir(".")
        .env("CARGO_TARGET_DIR", "t")
        .env_remove("CARGO_BUILD_BUILD_DIR");
    let folders = build_folders(&relative);
    assert!(folders.iter().all(|path| path.is_absolute()), "{folders:?}");
    assert!(
        folders.iter().any(|path| path.ends_with("t")),
        "{folders:?}"
    );
}

/// A process of its own group that computes for `seconds` and carries `--out-dir <dir>`.
#[cfg(target_os = "linux")]
fn compiler_outside(dir: &Path, seconds: u32) -> std::process::Child {
    use std::os::unix::process::CommandExt;
    let script =
        format!("end=$(( $(date +%s) + {seconds} )); while [ $(date +%s) -lt $end ]; do :; done");
    let mut command = Command::new("sh");
    command
        .args(["-c", &script, "rustc", "--out-dir"])
        .arg(dir)
        .process_group(0);
    command.spawn().unwrap()
}

/// What a build leaves running in its group is stopped when the build ends.
#[cfg(target_os = "linux")]
#[test]
fn a_descendant_left_in_the_group_is_stopped_when_the_leader_ends() {
    let folder = tempfile::tempdir().unwrap();
    let pid_file = folder.path().join("pid");
    let script = format!("sleep 60 & echo $! > {}; echo left", pid_file.display());
    let output = run(&mut shell(&script), SECOND, FAR).unwrap();
    assert!(output.status.success());
    let pid = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .to_owned();
    let gone = || {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |text| {
            text.rsplit_once(") ").is_some_and(|r| r.1.starts_with('Z'))
        })
    };
    let until = Instant::now() + Duration::from_secs(5);
    while !gone() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(gone(), "process {pid} still runs");
}

/// A folder named with parent components is the folder a compiler reports, without them.
#[test]
fn a_folder_with_parent_components_is_named_without_them() {
    let mut command = Command::new("true");
    command
        .current_dir("/")
        .env("CARGO_TARGET_DIR", "a/../b/./c");
    assert!(build_folders(&command).contains(&PathBuf::from("/b/c")));
}

/// A `..` after a link goes up from the folder the link names, not from the link's own parent.
#[test]
fn a_parent_component_after_a_link_is_resolved_on_the_real_folder() {
    let root = tempfile::tempdir().unwrap();
    let real = root.path().canonicalize().unwrap().join("real/deep");
    std::fs::create_dir_all(&real).unwrap();
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let named = link.join("..").join("out");
    assert_eq!(
        super::without_parents(&named),
        real.parent().unwrap().join("out")
    );
}
