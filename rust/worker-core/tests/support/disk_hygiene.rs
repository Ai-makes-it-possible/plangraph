//! Shared fixtures of the disk-hygiene CLI tests: a repository with linked worktrees to sweep.
use pg_worker_core::host_command;
use std::{fs, path::Path, process::Command, time::Duration};

/// Run the hygiene CLI without inheriting configured roots, cache paths or pressure limits.
#[allow(dead_code)] // The in-process binary tests use only the repository fixture below.
pub fn hygiene_command(binary: &str) -> Command {
    let mut command = Command::new(binary);
    for name in [
        "PLANGRAPH_HAND_WRITER_ROOTS",
        "PLANGRAPH_BUILD_MOUNTS",
        "PLANGRAPH_WORKTREE_MOUNTS",
        "PLANGRAPH_CARGO_TARGET_DIR",
        "PLANGRAPH_CARGO_TARGET_CAP_GB",
        "PLANGRAPH_POOL_SLOTS",
        "PLANGRAPH_SPAWN_STATE",
        "PLANGRAPH_WORK_COPY_DSN",
        "PG_TEST_BUILD_MOUNT",
        "PG_PROCESS_INVENTORY",
        "PG_PROCESS_CWD_READER",
        "XDG_CACHE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "DBUS_SESSION_BUS_ADDRESS",
        "PG_DISK_FLOOR_GIB",
        "PG_DISK_HOLD_GIB",
        "PG_DISK_RESUME_GIB",
    ] {
        command.env_remove(name);
    }
    command
}

/// Bind lookup paths and the user manager socket to this fixture's directory.
#[allow(dead_code)]
pub fn fixture_environment(command: &mut Command, home: &Path) {
    pg_worker_core::git_test_support::set_fixture_home(command, home);
    command
        .current_dir(home)
        .env("TMPDIR", home)
        .env("XDG_RUNTIME_DIR", home.join("runtime"))
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}", home.join("runtime/bus").display()),
        )
        .env("HOST_LINK_ID", "fixture");
}

/// Capture a fixture subprocess without waiting for inherited pipe writers.
#[allow(dead_code)]
pub fn capture(command: &mut Command) -> std::process::Output {
    host_command::capture(command, Duration::from_secs(45))
        .unwrap_or_else(|error| panic!("fixture command {command:?}: {error}"))
}

/// Run in-process cleanup probes with private config and journals, as well as private checkouts.
#[allow(dead_code)]
pub fn isolated_test(configure: impl FnOnce(&mut Command)) -> bool {
    const CHILD: &str = "PG_DISK_HYGIENE_ISOLATED_TEST";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let thread = std::thread::current();
    let name = thread.name().expect("named disk hygiene test thread");
    let home = tempfile::tempdir().unwrap();
    let executable = std::env::current_exe().unwrap();
    let mut child = hygiene_command(executable.to_str().unwrap());
    fixture_environment(&mut child, home.path());
    child.args(["--exact", name]).env(CHILD, "1");
    configure(&mut child);
    let output = capture(&mut child);
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{name}:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

#[cfg(target_os = "linux")]
const CARGO_FIXTURE_CHILD: &str = "PG_DISK_HYGIENE_CARGO_FIXTURE_CHILD";

/// Wait for the parent to close the input pipe with a fixed upper bound.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub fn cargo_fixture_child() -> bool {
    use std::os::fd::AsRawFd;

    if std::env::var_os(CARGO_FIXTURE_CHILD).is_none() {
        return false;
    }
    // SAFETY: the static name is NUL-terminated and remains live for prctl.
    assert_eq!(
        unsafe { libc::prctl(libc::PR_SET_NAME, c"cargo".as_ptr()) },
        0
    );
    let stdin = std::io::stdin();
    let mut fd = libc::pollfd {
        fd: stdin.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: fd points to one live pollfd and stdin remains open during the call.
    assert_eq!(unsafe { libc::poll(&mut fd, 1, 50_000) }, 1);
    assert_ne!(fd.revents & libc::POLLHUP, 0);
    true
}

/// Reap the fixture within a fixed budget, including after a panic in the test.
#[cfg(target_os = "linux")]
struct FixtureChild(std::process::Child);

#[cfg(target_os = "linux")]
impl FixtureChild {
    /// Check exit without blocking on the child.
    fn finish(&mut self) -> std::io::Result<std::process::ExitStatus> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.0.try_wait()? {
                return Ok(status);
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "fixture cargo child did not exit",
                ));
            }
            std::thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for FixtureChild {
    fn drop(&mut self) {
        if self.0.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.0.kill();
            let _ = self.finish();
        }
    }
}

/// Start the child with its cwd and open descriptor set before it serves as live build evidence.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub fn with_live_cargo<T>(test: &str, cwd: &Path, file: &Path, sweep: impl FnOnce() -> T) -> T {
    use std::process::Stdio;

    let mut child = FixtureChild(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test])
            .env(CARGO_FIXTURE_CHILD, "1")
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(fs::File::open(file).unwrap())
            .spawn()
            .unwrap(),
    );
    let result = sweep();
    assert!(
        child.0.try_wait().unwrap().is_none(),
        "fixture cargo child exited during sweep"
    );
    drop(child.0.stdin.take());
    assert!(child.finish().unwrap().success());
    result
}

/// Run Git against the fixture repository with capped output and execution time.
pub fn git(repo: &Path, args: &[&str]) {
    host_command::output(
        pg_worker_core::git_test_support::command(repo)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args),
        Duration::from_secs(10),
    )
    .unwrap();
}
/// Create independent linked checkouts, including a dirty one, under a temporary root.
pub fn fixture() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("main");
    let root = tmp.path().join("trees");
    fs::create_dir(&repo).unwrap();
    fs::create_dir(&root).unwrap();
    git(&repo, &["init", "-qb", "main"]);
    fs::write(repo.join(".gitignore"), "target/\nnode_modules/\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "one"]);
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    for name in ["pinned", "dirty", "live", "clean"] {
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-qb",
                name,
                root.join(name).to_str().unwrap(),
            ],
        );
        fs::create_dir(root.join(name).join("target")).unwrap();
        fs::write(root.join(name).join("target/cache"), [0u8; 64]).unwrap();
    }
    fs::write(root.join("dirty/untracked"), "valuable").unwrap();
    (tmp, repo, root)
}
