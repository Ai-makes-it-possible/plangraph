//! Capture an adapter reply without leaving readers attached to escaped descendants.
use std::{
    io::{self, Read, Write},
    os::fd::AsRawFd,
    process::{Child, Output},
    time::{Duration, Instant},
};

/// Own all three pipes until the adapter exits or the capture deadline expires.
pub(super) fn capture(mut child: Child, request: &[u8], timeout: Duration) -> io::Result<Output> {
    let result = exchange(&mut child, request, timeout);
    if result.is_err() {
        kill_group(&child);
        let _ = child.wait();
    }
    result
}

/// Put all three parent ends in nonblocking mode so the daemon can close them on time.
fn nonblocking(fd: &impl AsRawFd) -> io::Result<()> {
    let fd = fd.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn kill_group(child: &Child) {
    unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
}

fn timeout_error() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "launch adapter timed out")
}

/// Drain each stream under the child deadline and a short post-exit EOF deadline.
fn exchange(child: &mut Child, request: &[u8], timeout: Duration) -> io::Result<Output> {
    let mut input = child.stdin.take();
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    nonblocking(input.as_ref().expect("piped adapter stdin"))?;
    nonblocking(out.as_ref().expect("piped adapter stdout"))?;
    nonblocking(err.as_ref().expect("piped adapter stderr"))?;
    let mut sent = 0;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut status = None;
    let mut deadline = Instant::now() + timeout;
    loop {
        if status.is_none() {
            if let Some(exited) = child.try_wait()? {
                status = Some(exited);
                input = None;
                kill_group(child);
                deadline = Instant::now() + Duration::from_secs(1);
            }
        }
        if let Some(status) = status.filter(|_| out.is_none() && err.is_none()) {
            return Ok(Output {
                status,
                stdout,
                stderr,
            });
        }
        if Instant::now() >= deadline {
            return Err(timeout_error());
        }
        let wrote = write_request(&mut input, request, &mut sent)?;
        let read_out = read_chunk(&mut out, &mut stdout, super::MAX_ADAPTER_BYTES + 1)?;
        let read_err = read_chunk(&mut err, &mut stderr, 8192)?;
        if !wrote && !read_out && !read_err {
            std::thread::sleep(
                Duration::from_millis(10).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }
}

/// Send one portion of the request and close stdin at EOF.
fn write_request(
    input: &mut Option<impl Write>,
    request: &[u8],
    sent: &mut usize,
) -> io::Result<bool> {
    let Some(writer) = input else {
        return Ok(false);
    };
    match writer.write(&request[*sent..]) {
        Ok(count) => {
            *sent += count;
            if count == 0 || *sent == request.len() {
                input.take();
            }
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
            input.take();
            Ok(true)
        }
        Err(error) if transient(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Drain excess data without retaining more than the protocol allows.
fn read_chunk(pipe: &mut Option<impl Read>, kept: &mut Vec<u8>, cap: usize) -> io::Result<bool> {
    let Some(reader) = pipe else {
        return Ok(false);
    };
    let mut bytes = [0; 8192];
    match reader.read(&mut bytes) {
        Ok(0) => {
            pipe.take();
            Ok(true)
        }
        Ok(count) => {
            kept.extend_from_slice(&bytes[..count.min(cap.saturating_sub(kept.len()))]);
            Ok(true)
        }
        Err(error) if transient(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

fn transient(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::{tests::script, LaunchAdapter};
    use pg_worker_core::cargo_build_target::{Placement, BUILD_MOUNTS, PIN_ENV};
    use serde_json::json;
    use std::{
        env, fs,
        path::{Path, PathBuf},
        process::Command,
        time::Duration,
    };

    /// Run request tests with isolated process-level mount configuration.
    fn with_configured_mount(test: &str, check: impl FnOnce(&Path)) {
        const CASE: &str = "PG_TEST_LAUNCH_MOUNT_CASE";
        if env::var(CASE).as_deref() == Ok(test) {
            let mount = PathBuf::from(env::var_os(BUILD_MOUNTS).unwrap());
            check(&mount);
            fs::write(mount.join("checked"), "").unwrap();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let muse = dir.path().join("muse");
        pg_worker_core::executable_test_support::write_private_executable(
            &muse,
            "#!/bin/sh\nexit 0\n",
        );
        let route_policy = dir.path().join("route-policy.json");
        fs::write(&route_policy, r#"{"paused_harnesses":{}}"#).unwrap();
        let path = env::join_paths(
            std::iter::once(dir.path().to_path_buf())
                .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
        )
        .unwrap();
        let module = module_path!().split_once("::").unwrap().1;
        let output = Command::new(env::current_exe().unwrap())
            .args(["--exact", &format!("{module}::{test}"), "--nocapture"])
            .env(CASE, test)
            .env(BUILD_MOUNTS, dir.path())
            .env("PATH", path)
            .env("PLANGRAPH_ROUTE_POLICY", route_policy)
            .env_remove(PIN_ENV)
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("PLANGRAPH_DISK_MIN_FREE_PERCENT")
            .env("XDG_CONFIG_HOME", dir.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(dir.path().join("checked").is_file(), "{output:?}");
    }

    /// Review preparation has no dependency on the configured Cargo mount.
    #[test]
    fn review_request_skips_cargo_admission_with_configured_mount() {
        with_configured_mount(
            "review_request_skips_cargo_admission_with_configured_mount",
            |mount| assert_private_review_target(mount, &|key| env::var_os(key)),
        );
    }

    /// Native Muse inherits the isolated target and transfers its cleanup ownership.
    #[test]
    fn native_muse_review_uses_a_private_target_with_configured_mount() {
        with_configured_mount(
            "native_muse_review_uses_a_private_target_with_configured_mount",
            |root| {
                let adapter = LaunchAdapter::from_lookup(&|key| env::var_os(key));
                for dry_run in [false, true] {
                    let run_id = pg_worker_core::run::record::new_run_id();
                    let request = json!({"role":"review", "run_id":run_id, "cwd":root, "prompt":"fixture",
                    "leg":crate::muse::leg(), "dry_run":dry_run});
                    let launch = adapter
                        .request(root, &request, Duration::from_secs(5))
                        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
                    assert_eq!(Path::new(&launch.spec.argv[0]), root.join("muse"));
                    let target = PathBuf::from(&launch.spec.env["CARGO_TARGET_DIR"]);
                    assert_eq!(
                        target.parent().unwrap().parent().unwrap(),
                        root.join("launch").join(&run_id)
                    );
                    assert_eq!(
                        launch.spec.env["CARGO_TARGET_DIR"],
                        launch.spec.env["CARGO_BUILD_BUILD_DIR"]
                    );
                    assert_eq!(launch.cargo_target.is_some(), !dry_run);
                    assert_eq!(target.is_dir(), !dry_run);
                    drop(launch);
                    assert!(!target.exists());
                }
            },
        );
    }

    /// The frozen adapter prepares the pinned AGY template and Rust binds Helium.
    #[test]
    fn helium_review_rewrites_only_the_legacy_adapter_model_argument() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("fixture-python");
        pg_worker_core::executable_test_support::write_private_executable(
            &program,
            r#"#!/bin/sh
set -eu
grep -q '"id":"agy-gemini-4-hydrogen-high"'
printf '{"argv":["agy","--model","gemini-4-hydrogen-high","--mode","plan"],"cwd":"%s","stdin":null,"env":{}}\n' "$(dirname "$0")"
"#,
        );
        let adapter = LaunchAdapter::from_lookup(&|key| {
            (key == "PG_SPAWND_PYTHON").then(|| program.clone().into_os_string())
        });
        let request = json!({"role":"review","leg":{"id":"agy-gemini-helium-high","model":"gemini-helium-high","harness":"agy"}});
        let launch = adapter
            .request(dir.path(), &request, Duration::from_secs(5))
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(
            launch.spec.argv,
            ["agy", "--model", "gemini-helium-high", "--mode", "plan"]
        );
    }

    /// The host profile can configure a build mount without exporting it to the daemon.
    #[test]
    fn review_request_uses_build_mounts_from_the_host_profile() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("plangraph")).unwrap();
        fs::write(
            root.join("plangraph/hosts.json"),
            json!({"self":"fixture", "hosts":[{"id":"fixture", "repos":{"plangraph":{"root":root}}}]}).to_string(),
        )
        .unwrap();
        let profile = pg_worker_core::host_profile::HostProfile::path_in(root, "fixture");
        fs::create_dir_all(profile.parent().unwrap()).unwrap();
        fs::write(
            profile,
            "host = 'fixture'\n[[drives]]\npath = '/mnt/fixture-build'\nroles = ['build']\norder = 1\nmin_free_gb = 1\n",
        )
        .unwrap();
        assert_private_review_target(root, &|key| {
            (key == "XDG_CONFIG_HOME").then(|| root.as_os_str().to_owned())
        });
    }

    /// Assert the private target passed to the adapter for both live requests and dry runs.
    fn assert_private_review_target(
        root: &Path,
        lookup: &dyn Fn(&str) -> Option<std::ffi::OsString>,
    ) {
        let python = root.join("python");
        pg_worker_core::executable_test_support::write_private_executable(
            &python,
            r#"#!/bin/sh
set -eu
cat >/dev/null
test -z "${PLANGRAPH_BUILD_MOUNTS-}"
test -d "$CARGO_TARGET_DIR"
test "$CARGO_TARGET_DIR" = "$CARGO_BUILD_BUILD_DIR"
printf '%s' "$PLANGRAPH_ADMITTED_CARGO_TARGET" > "${0%/*}/received"
printf '{"argv":["true"],"cwd":"%s","stdin":null,"env":{"CARGO_TARGET_DIR":"%s","PLANGRAPH_ADMITTED_CARGO_TARGET":"adapter-only"}}\n' "${0%/*}" "$CARGO_TARGET_DIR"
"#,
        );
        let adapter = LaunchAdapter::from_lookup(&|key| match key {
            "PG_SPAWND_PYTHON" => Some(python.clone().into_os_string()),
            _ => lookup(key),
        });
        for dry_run in [false, true] {
            let run_id = pg_worker_core::run::record::new_run_id();
            let request = json!({"role":"review", "run_id":run_id, "dry_run":dry_run});
            let launch = adapter
                .request(root, &request, Duration::from_secs(5))
                .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
            let target = PathBuf::from(&launch.spec.env["CARGO_TARGET_DIR"]);
            let pin: Placement =
                serde_json::from_slice(&fs::read(root.join("received")).unwrap()).unwrap();
            assert_eq!(pin, Placement::legacy(target.to_path_buf()));
            assert_eq!(target.file_name().unwrap(), "cargo-target");
            assert_eq!(
                target.parent().unwrap().parent().unwrap(),
                root.canonicalize().unwrap().join("launch").join(run_id)
            );
            assert_eq!(target.exists(), !dry_run);
            assert!(!launch.spec.env.contains_key(PIN_ENV));
            drop(launch);
            assert!(!target.exists());
        }
    }

    /// Implement preparation leaves the configured drive available for writer admission.
    #[test]
    fn implement_request_keeps_the_build_mount_configuration() {
        with_configured_mount(
            "implement_request_keeps_the_build_mount_configuration",
            |mount| {
                fs::write(
                    mount.join("spec.json"),
                    json!({"argv":["true"],"cwd":mount,"stdin":null,"env":{}}).to_string(),
                )
                .unwrap();
                let adapter = script(
                    mount,
                    r#"cat >/dev/null; cat "$PLANGRAPH_BUILD_MOUNTS/spec.json""#,
                );
                adapter
                    .request(mount, &json!({"role":"implement"}), Duration::from_secs(5))
                    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
            },
        );
    }

    /// Older adapters may leave Cargo placement to the child.
    #[test]
    fn review_request_accepts_an_adapter_reply_without_cargo_target() {
        let dir = tempfile::tempdir().unwrap();
        let python = dir.path().join("python");
        pg_worker_core::executable_test_support::write_private_executable(
            &python,
            r#"#!/bin/sh
set -eu
cat >/dev/null
test -d "$CARGO_TARGET_DIR"
printf '%s' "$CARGO_TARGET_DIR" > "${0%/*}/received"
printf '{"argv":["true"],"cwd":"%s","stdin":null,"env":{}}\n' "${0%/*}"
"#,
        );
        let adapter = LaunchAdapter::from_lookup(&|key| match key {
            "PG_SPAWND_PYTHON" => Some(python.clone().into_os_string()),
            BUILD_MOUNTS => Some(dir.path().as_os_str().to_owned()),
            _ => None,
        });
        let request = json!({"role":"review", "run_id":"run-fixture"});
        let launch = adapter
            .request(dir.path(), &request, Duration::from_secs(5))
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert!(launch.spec.env.is_empty());
        let target = fs::read_to_string(dir.path().join("received")).unwrap();
        assert!(!Path::new(&target).exists());
    }

    /// A host without build mounts leaves a review on its existing warm Cargo target.
    #[test]
    fn review_request_without_build_mounts_keeps_the_adapter_target() {
        let dir = tempfile::tempdir().unwrap();
        let python = dir.path().join("python");
        pg_worker_core::executable_test_support::write_private_executable(
            &python,
            r#"#!/bin/sh
set -eu
cat >/dev/null
printf '{"argv":["true"],"cwd":"%s","stdin":null,"env":{"CARGO_TARGET_DIR":"%s/warm-target"}}\n' "${0%/*}" "${0%/*}"
"#,
        );
        let adapter = LaunchAdapter::from_lookup(&|key| {
            (key == "PG_SPAWND_PYTHON").then(|| python.clone().into_os_string())
        });
        let launch = adapter
            .request(
                dir.path(),
                &json!({"role":"review", "run_id":"run-fixture"}),
                Duration::from_secs(5),
            )
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(
            Path::new(&launch.spec.env["CARGO_TARGET_DIR"]),
            dir.path().join("warm-target")
        );
        assert!(!dir.path().join("launch").exists());
    }

    /// An escaped descendant can keep its pipe ends, but the adapter must release ours.
    #[test]
    fn launch_adapter_closes_pipes_held_by_an_escaped_child() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("escaped");
        let adapter = script(
            dir.path(),
            &format!(
                "setsid sh -c 'echo \"$$\" > \"$1\"; exec sleep 30' sh '{}' &\nsleep 0.2",
                pid_file.display()
            ),
        );
        let result = adapter.request(dir.path(), &json!({}), Duration::from_secs(5));
        let pid: i32 = std::fs::read_to_string(pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let targets: Vec<_> = [1, 2]
            .map(|fd| std::fs::read_link(format!("/proc/{pid}/fd/{fd}")).unwrap())
            .into();
        let open = std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .flatten()
            .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|pipe| targets.contains(&pipe)));
        unsafe { libc::kill(pid, libc::SIGKILL) };
        assert!(result.is_err());
        assert!(!open, "launch adapter kept the escaped process pipes open");
    }
}
