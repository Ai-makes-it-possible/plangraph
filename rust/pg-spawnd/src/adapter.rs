use crate::errors::ToolError;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) struct Adapter<'a>(pub &'a Path);

/// Build the configured route adapter, optionally scoping a detached spawn.
pub(crate) fn command(scoped_spawn: bool) -> Result<Command, ToolError> {
    let (program, python_adapter): (OsString, _) =
        if let Some(program) = std::env::var_os("PG_SPAWND_ADAPTER") {
            if !Path::new(&program).is_absolute() {
                return Err(ToolError::Internal("route adapter could not start".into()));
            }
            (program, false)
        } else {
            (
                std::env::var_os("PG_SPAWND_PYTHON")
                    .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into()),
                true,
            )
        };
    let mut cmd = if scoped_spawn {
        scoped_spawn_command(&program, |program| Command::new(program)).map_err(|error| {
            ToolError::Internal(format!("cannot determine spawn adapter cgroup: {error}"))
        })?
    } else {
        Command::new(program)
    };
    if python_adapter {
        apply_python_source(&mut cmd);
        cmd.args(["-m", "plangraph.spawner.cli"]);
    }
    Ok(cmd)
}

/// Preserve the configured package search path and add the trusted checkout as a fallback.
/// The caller may be inside a different project's checkout.
pub(crate) fn apply_python_source(command: &mut Command) {
    let source = |root: &Path| {
        let src = root.join("src");
        src.join("plangraph/spawner/cli.py")
            .is_file()
            .then_some(src)
    };
    let checkout = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.ancestors().find_map(source))
        .or_else(|| {
            let path = crate::worker_liveness::registry_path().ok()?;
            let registry = pg_worker_core::host_projection::read_file(&path).ok()?;
            let root = pg_worker_core::hosts::trusted_checkout(&registry, &std::env::home_dir()?)?;
            source(&root)
        });
    if let Some(src) = checkout {
        let inherited = std::env::var_os("PYTHONPATH").unwrap_or_default();
        let paths = std::env::split_paths(&inherited)
            .filter(|path| !path.as_os_str().is_empty())
            .chain([src]);
        if let Ok(paths) = std::env::join_paths(paths) {
            command.env("PYTHONPATH", paths);
        }
    }
}

#[cfg(target_os = "linux")]
#[path = "adapter_scope.rs"]
mod scope;

/// Build a seat launcher with the caller's command settings, scoped when invoked by serve.
pub(crate) fn scoped_spawn_command(
    program: &OsStr,
    make: impl FnOnce(&OsStr) -> Command,
) -> io::Result<Command> {
    #[cfg(target_os = "linux")]
    let command = scope::scope_spawn(
        program,
        std::env::var_os("PLANGRAPH_SUPERVISOR_SCOPE").as_deref(),
        || std::fs::read_to_string("/proc/self/cgroup"),
        make,
    )?;
    #[cfg(not(target_os = "linux"))]
    let command = make(program);
    Ok(pg_worker_core::priority::agent(command))
}

fn drain(mut reader: impl Read, cap: usize) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buf = [0; 8192];
    while let Ok(n) = reader.read(&mut buf) {
        if n == 0 {
            break;
        }
        kept.extend_from_slice(&buf[..n.min(cap - kept.len())]);
    }
    kept
}
impl Adapter<'_> {
    pub(crate) fn run(
        &self,
        args: &[String],
        timeout: Duration,
    ) -> Result<(i32, Vec<u8>, String), ToolError> {
        self.run_input(args, timeout, None)
    }

    pub(crate) fn run_input(
        &self,
        args: &[String],
        timeout: Duration,
        input: Option<&str>,
    ) -> Result<(i32, Vec<u8>, String), ToolError> {
        let spawn = args.first().is_some_and(|verb| verb == "spawn");
        let mut cmd = command(spawn)?;
        cmd.arg("--state").arg(self.0).args(args);
        run_command_input(cmd, timeout, input)
    }
}

/// Run `cmd` in its own process group with piped, bounded output: `(exit code, stdout, last
/// stderr line)`. A command past `timeout` is killed with its group.
pub(crate) fn run_command(
    cmd: Command,
    timeout: Duration,
) -> Result<(i32, Vec<u8>, String), ToolError> {
    run_command_input(cmd, timeout, None)
}

/// How readiness asks whether a command would start. A Python module imported for the question
/// leaves no bytecode in the checkout.
pub(crate) fn run_probe(
    mut command: Command,
    timeout: Duration,
) -> Result<(i32, Vec<u8>, String), ToolError> {
    command.env("PYTHONDONTWRITEBYTECODE", "1");
    run_command(command, timeout)
}

pub(crate) fn run_command_input(
    mut cmd: Command,
    timeout: Duration,
    input: Option<&str>,
) -> Result<(i32, Vec<u8>, String), ToolError> {
    {
        cmd.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = pg_worker_core::stall::spawn_retrying(&mut cmd)
            .map_err(|e| ToolError::AdapterStart(format!("route adapter could not start: {e}")))?;
        if let Some(input) = input {
            let bytes = input.as_bytes().to_vec();
            let mut stdin = child.stdin.take().unwrap();
            std::thread::spawn(move || {
                let _ = stdin.write_all(&bytes);
            });
        }
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        let out_send = send.clone();
        std::thread::spawn(move || {
            let _ = out_send.send((true, drain(stdout, 4 * 1024 * 1024)));
        });
        std::thread::spawn(move || {
            let _ = send.send((false, drain(stderr, 8192)));
        });
        let start = Instant::now();
        let status = loop {
            if let Ok(Some(status)) = child.try_wait() {
                break Some(status);
            }
            if start.elapsed() >= timeout {
                #[cfg(unix)]
                unsafe {
                    libc::killpg(child.id() as i32, libc::SIGKILL);
                }
                #[cfg(windows)]
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        for _ in 0..2 {
            // Detach blocked readers: escaped descendants can keep their pipes open.
            let (is_stdout, bytes) = receive
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| ToolError::Internal("route adapter timed out".into()))?;
            if is_stdout {
                stdout = bytes;
            } else {
                stderr = bytes;
            }
        }
        let status = status.ok_or_else(|| ToolError::Internal("route adapter timed out".into()))?;
        let line = pg_worker_core::redact::redact(
            String::from_utf8_lossy(&stderr)
                .lines()
                // The CLI prints its refusal last; host banners and warnings come first.
                .rev()
                .find(|line| !line.trim().is_empty())
                .unwrap_or(""),
        )
        .chars()
        .take(300)
        .collect();
        Ok((status.code().unwrap_or(-1), stdout, line))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    // PG_SPAWND_ADAPTER is process-global: the tests that set it run one at a time.
    static ADAPTER_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    /// An executable outside the checkout finds the spawner through the trusted registry.
    fn lifecycle_adapter_imports_without_pythonpath() {
        const CHILD: &str = "PG_TEST_ADAPTER_NO_PYTHONPATH";
        let dir = tempfile::tempdir().unwrap();
        if std::env::var_os(CHILD).is_none() {
            let checkout = crate::test_python::cargo_manifest::manifest_dir()
                .join("../..")
                .canonicalize()
                .unwrap();
            pg_worker_core::git_test_support::host_registry(dir.path(), &checkout, dir.path());
            let executable = std::env::current_exe().unwrap();
            let detached = dir.path().join("adapter-test");
            if std::fs::hard_link(&executable, &detached).is_err() {
                pg_worker_core::executable_test_support::write_executable(
                    &detached,
                    std::fs::read(&executable).unwrap(),
                );
            }
            let python = crate::test_python::command();
            let out = Command::new(detached)
                .args([
                    "--exact",
                    std::thread::current().name().unwrap(),
                    "--nocapture",
                ])
                .current_dir(dir.path())
                .env(CHILD, "1")
                .env("HOME", dir.path())
                .env("XDG_CONFIG_HOME", dir.path())
                .env("PG_SPAWND_PYTHON", python.get_program())
                .env("PYTHONDONTWRITEBYTECODE", "1")
                .env_remove("PG_SPAWND_ADAPTER")
                .env_remove("PYTHONHOME")
                .env_remove("PYTHONPATH")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "stdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        let (code, _, error) = Adapter(dir.path())
            .run(&["--help".into()], Duration::from_secs(10))
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(code, 0, "{error}");
    }

    #[test]
    fn timeout_kills_group_and_bounds_capture() {
        let _env = ADAPTER_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let script = dir.join("adapter");
        let pidfile = dir.join("pid");
        let pipe = dir.join("group");
        let pipe_name = std::ffi::CString::new(pipe.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe_name.as_ptr(), 0o600) }, 0);
        let pipe = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(pipe)
            .unwrap();
        pg_worker_core::executable_test_support::write_executable(
            &script,
            "#!/bin/sh\nexec 3>\"$2/group\" || exit 1\nsleep 30 &\necho $$ > \"$2/pid\"\nwait\n",
        );
        // Retry if the timeout arrived before the shell published that it started the child.
        let mut checked = false;
        for timeout in [300, 1_000, 3_000, 10_000].map(Duration::from_millis) {
            let _ = std::fs::remove_file(&pidfile);
            std::env::set_var("PG_SPAWND_ADAPTER", &script);
            let start = Instant::now();
            let result = Adapter(dir).run(&[], timeout);
            let elapsed = start.elapsed();
            std::env::remove_var("PG_SPAWND_ADAPTER");
            let error = result.unwrap_err();
            assert!(matches!(error, ToolError::Internal(ref s) if s == "route adapter timed out"));
            assert!(elapsed < timeout + Duration::from_secs(10), "{elapsed:?}");
            let Some(pid) = std::fs::read_to_string(&pidfile)
                .ok()
                .and_then(|text| text.trim().parse::<libc::id_t>().ok())
            else {
                continue;
            };
            // A recycled PID can belong to an unrelated process. Probe child status
            // without consuming it, and exclude children of sibling tests on Linux.
            let options = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
            #[cfg(target_os = "linux")]
            let options = options | libc::__WNOTHREAD;
            let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::uninit();
            let wait = unsafe { libc::waitid(libc::P_PID, pid, info.as_mut_ptr(), options) };
            assert_eq!(
                (wait, std::io::Error::last_os_error().raw_os_error()),
                (-1, Some(libc::ECHILD)),
                "adapter shell was not reaped"
            );
            // The background child inherits the FIFO writer. Hangup proves that
            // the group closed its copies, even if a killed child is still a zombie.
            let mut group = libc::pollfd {
                fd: pipe.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut group, 1, 2_000) };
            assert!(
                ready == 1 && group.revents & libc::POLLHUP != 0,
                "adapter group still holds the fixture pipe"
            );
            checked = true;
            break;
        }
        assert!(checked, "the adapter script never started");
        assert_eq!(drain(&b"abcdef"[..], 3), b"abc");
    }
    fn escaped_descendant_is_bounded(timeout: Duration) {
        let _env = ADAPTER_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(pg_worker_core::run::record::new_run_id());
        std::fs::create_dir(&dir).unwrap();
        let script = dir.join("adapter");
        {
            pg_worker_core::executable_test_support::write_executable(
                &script,
                format!(
                    "#!/bin/sh\nsetsid sleep 30 &\necho $! > '{}'\nprintf '{{}}'\n{}\n",
                    dir.join("escaped-pid").display(),
                    if timeout.as_secs() == 30 {
                        "exit 0"
                    } else {
                        "sleep 30"
                    }
                ),
            );
            std::env::set_var("PG_SPAWND_ADAPTER", &script);
            let start = Instant::now();
            let result = Adapter(&dir).run(&[], timeout);
            std::env::remove_var("PG_SPAWND_ADAPTER");
            let elapsed = start.elapsed();
            let pid: i32 = std::fs::read_to_string(dir.join("escaped-pid"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
            assert!(
                matches!(result, Err(ToolError::Internal(ref s)) if s == "route adapter timed out")
            );
            assert!(elapsed < Duration::from_secs(4));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn escaped_descendant_after_exit_is_bounded() {
        escaped_descendant_is_bounded(Duration::from_secs(30));
    }
    #[test]
    fn escaped_descendant_after_timeout_is_bounded() {
        escaped_descendant_is_bounded(Duration::from_millis(300));
    }
    #[test]
    fn refusal_is_the_last_stderr_line() {
        let _env = ADAPTER_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(pg_worker_core::run::record::new_run_id());
        std::fs::create_dir(&dir).unwrap();
        let script = dir.join("adapter");
        pg_worker_core::executable_test_support::write_executable(
            &script,
            "#!/bin/sh\necho \"host banner\" >&2\necho \"deprecated config\" >&2\necho \"refused: accepted names: codex\" >&2\necho >&2\nexit 2\n",
        );
        std::env::set_var("PG_SPAWND_ADAPTER", &script);
        let result = Adapter(&dir).run(&[], Duration::from_secs(5));
        std::env::remove_var("PG_SPAWND_ADAPTER");
        let Ok((code, _, line)) = result else {
            panic!("adapter failed")
        };
        assert_eq!((code, line.as_str()), (2, "refused: accepted names: codex"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
