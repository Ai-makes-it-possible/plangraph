//! Shared fixtures of the disk-hygiene CLI tests: a repository with linked worktrees to sweep.
use pg_worker_core::host_command;
use std::{fs, path::Path, process::Command, time::Duration};
#[path = "disk_hygiene_floor.rs"]
pub mod floor;

/// Run the hygiene CLI without inheriting configured roots, cache paths or pressure limits.
#[allow(dead_code)] // The in-process binary tests use only the repository fixture below.
pub fn hygiene_command(binary: &str, home: &Path) -> Command {
    let mut command = Command::new(binary);
    for name in [
        "PLANGRAPH_HAND_WRITER_ROOTS",
        "PLANGRAPH_HAND_WRITER_APPLY",
        "PLANGRAPH_BUILD_MOUNTS",
        "PLANGRAPH_WORKTREE_MOUNTS",
        "PLANGRAPH_CARGO_TARGET_DIR",
        "PLANGRAPH_CARGO_TARGET_CAP_GB",
        "PLANGRAPH_POOL_SLOTS",
        "PLANGRAPH_SPAWN_STATE",
        "PLANGRAPH_WORK_COPY_DSN",
        "PG_TEST_BUILD_MOUNT",
        "PG_PROCESS_INVENTORY",
        "PG_DISK_HYGIENE_DELETE",
        "PG_PROCESS_CWD_READER",
        "XDG_CACHE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "DBUS_SESSION_BUS_ADDRESS",
        "PG_DISK_FLOOR_GIB",
        "PG_DISK_HOLD_GIB",
        "PG_DISK_RESUME_GIB",
        "PG_DISK_CLEANUP_FREE_PERCENT",
    ] {
        command.env_remove(name);
    }
    fixture_environment(&mut command, home);
    command
}

/// Set up a private fixture under an actual writable mount.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub fn mounted_hygiene_fixture() -> Option<(&'static Path, tempfile::TempDir)> {
    for mount in [Path::new("/dev/shm"), Path::new("/tmp")] {
        if pg_worker_core::disk_pressure::validate_work_mount(mount).is_err() {
            continue;
        }
        match tempfile::tempdir_in(mount) {
            Ok(dir) => return Some((mount, dir)),
            Err(error) if error.raw_os_error() == Some(libc::EROFS) => continue,
            Err(error) => panic!("fixture on {}: {error}", mount.display()),
        }
    }
    eprintln!("requires a writable mounted /dev/shm or /tmp");
    None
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

/// Put a `git` first on the child's PATH that runs `delay` when "directory arguments" matches
/// the shell pattern `slow`.
#[allow(dead_code)]
pub fn slow_git(child: &mut Command, tools: &Path, slow: &str, delay: &str) {
    let path = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .unwrap();
    let slow = slow.replace(' ', "\\ ");
    let script = format!(
        "#!/bin/sh\ncase \"$(pwd -P) $*\" in {slow}) {delay};; esac\nexec '{}' \"$@\"\n",
        real.display()
    );
    pg_worker_core::executable_test_support::write_script(tools, "git", &script);
    let dirs = std::iter::once(tools.to_path_buf()).chain(std::env::split_paths(&path));
    child.env("PATH", std::env::join_paths(dirs).unwrap());
}

/// A finished native run whose checkout is a worktree of `repo` under `state`.
#[allow(dead_code)]
pub fn finished_run(repo: &Path, state: &Path) -> std::path::PathBuf {
    let run = state.join("runs/run-a");
    let tree = run.join("worktree");
    fs::create_dir_all(&run).unwrap();
    git(
        repo,
        &["worktree", "add", "-qb", "run-a", tree.to_str().unwrap()],
    );
    let record = serde_json::json!({
        "repo": repo, "checkout": tree, "status": "completed", "ended": 1,
        "run_kind": "native-codex"
    });
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    tree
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
    let mut child = hygiene_command(executable.to_str().unwrap(), home.path());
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

/// Kernel paths for the one child this fixture started and keeps alive.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub struct LiveCargo {
    proc: std::path::PathBuf,
    descriptor: i32,
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
impl LiveCargo {
    /// Read the live child's actual working directory.
    pub fn cwd(&self) -> std::io::Result<std::path::PathBuf> {
        fs::read_link(self.proc.join("cwd"))
    }

    /// Read the actual file held open by the child.
    pub fn open_file(&self) -> std::io::Result<std::path::PathBuf> {
        fs::read_link(self.proc.join("fd").join(self.descriptor.to_string()))
    }
}

/// Wait for the child's atomic descriptor message on its private readiness pipe.
#[cfg(target_os = "linux")]
fn cargo_descriptor(stdout: &mut std::process::ChildStdout) -> std::io::Result<i32> {
    use std::{
        io::{self, Read},
        os::fd::AsRawFd,
    };

    let mut fd = libc::pollfd {
        fd: stdout.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: fd points to the one valid pipe descriptor throughout this call.
    match unsafe { libc::poll(&mut fd, 1, 10_000) } {
        -1 => return Err(io::Error::last_os_error()),
        0 => {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "fixture cargo child did not become ready",
            ))
        }
        _ => {}
    }
    let mut bytes = [0; std::mem::size_of::<i32>()];
    // The child writes one pipe-atomic message. Refuse a short read instead of waiting again.
    if stdout.read(&mut bytes)? != bytes.len() {
        return Err(io::Error::other("incomplete fixture descriptor message"));
    }
    Ok(i32::from_ne_bytes(bytes))
}

/// Hold a non-dumpable process in the real proc table while the CLI reads it.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub fn with_unreadable_proc<T>(binary: &str, path: &Path, run: impl FnOnce(u32) -> T) -> T {
    use std::process::Stdio;

    let mut child = FixtureChild(
        Command::new(binary)
            .arg("unreadable-cargo")
            .arg(path)
            .current_dir(path.parent().unwrap())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    cargo_descriptor(child.0.stdout.as_mut().unwrap()).unwrap();
    let pid = child.0.id();
    assert_eq!(
        fs::read_link(format!("/proc/{pid}/cwd"))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::PermissionDenied
    );
    let result = run(pid);
    drop(child.0.stdin.take());
    assert!(child.finish().unwrap().success());
    result
}

/// Start a named Cargo leader and give the sweep access to its observed kernel evidence.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub fn with_live_cargo<T>(
    binary: &str,
    cwd: &Path,
    file: &Path,
    sweep: impl FnOnce(&LiveCargo) -> T,
) -> T {
    use std::process::Stdio;

    let stderr = tempfile::NamedTempFile::new().unwrap();
    let diagnostics = || fs::read_to_string(stderr.path()).unwrap_or_default();
    let mut child = FixtureChild(
        Command::new(binary)
            .arg("cargo")
            .arg(file)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr.as_file().try_clone().unwrap())
            .spawn()
            .unwrap(),
    );
    let descriptor = cargo_descriptor(child.0.stdout.as_mut().unwrap())
        .unwrap_or_else(|error| panic!("{error}: {}", diagnostics()));
    let proc = std::path::PathBuf::from(format!("/proc/{}", child.0.id()));
    assert_eq!(
        fs::read_to_string(proc.join("comm")).unwrap().trim_end(),
        "cargo"
    );
    let live = LiveCargo { proc, descriptor };
    assert_eq!(live.cwd().unwrap(), cwd.canonicalize().unwrap());
    assert_eq!(live.open_file().unwrap(), file.canonicalize().unwrap());
    let result = sweep(&live);
    assert!(
        child.0.try_wait().unwrap().is_none(),
        "fixture cargo child exited during sweep: {}",
        diagnostics()
    );
    drop(child.0.stdin.take());
    let status = child
        .finish()
        .unwrap_or_else(|error| panic!("{error}: {}", diagnostics()));
    assert!(
        status.success(),
        "fixture cargo child exited with {status}: {}",
        diagnostics()
    );
    result
}

/// Create an old, marker-positive target in the supplied fixture checkout.
#[allow(dead_code)]
pub fn aged_rust_target(tree: &Path, size: usize) -> std::path::PathBuf {
    let path = tree.join("rust/target");
    fs::create_dir_all(path.join("debug")).unwrap();
    fs::write(path.join(".rustc_info.json"), "{}").unwrap();
    fs::write(path.join("debug/output"), vec![0u8; size]).unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(25 * 3600);
    for entry in ["", ".rustc_info.json", "debug", "debug/output"] {
        fs::File::open(path.join(entry))
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    path
}

/// Decode the report file that the CLI's printed line names.
#[allow(dead_code)]
pub fn printed_report(output: &std::process::Output) -> serde_json::Value {
    let line: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    serde_json::from_slice(&fs::read(line["report"].as_str().unwrap()).unwrap()).unwrap()
}

/// Require a healthy fixture CLI result and decode its report.
#[allow(dead_code)]
pub fn successful_report(output: &std::process::Output) -> serde_json::Value {
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let row = printed_report(output);
    assert_eq!(row.get("error"), Some(&serde_json::Value::Null), "{row:#}");
    row
}

/// Clone a fixture writer and mark its build target as old Cargo output.
#[allow(dead_code)]
pub fn idle_writer_target(repo: &Path, clone: &Path) -> std::path::PathBuf {
    git(
        repo,
        &[
            "clone",
            "-q",
            repo.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    let target = aged_rust_target(clone, 8192);
    let tag = target.join("CACHEDIR.TAG");
    fs::write(&tag, "Signature: 8a477f597d28d172789f06886806bc55").unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(25 * 3600);
    for path in [&tag, &target] {
        fs::File::open(path).unwrap().set_modified(old).unwrap();
    }
    target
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
