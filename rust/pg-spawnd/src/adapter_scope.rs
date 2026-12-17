//! Linux scope for adapters that start detached seat supervisors.

use std::{ffi::OsStr, process::Command};

/// Move the spawning adapter before it can fork a supervisor inside the daemon's service cgroup.
#[cfg(target_os = "linux")]
pub(super) fn scope_spawn(
    program: &OsStr,
    cgroups: &str,
    make: impl FnOnce(&OsStr) -> Command,
) -> Command {
    let in_serve = cgroups.lines().any(|line| {
        line.splitn(3, ':').nth(2).is_some_and(|path| {
            path.split('/')
                .any(|component| component == "pg-spawnd-serve.service")
        })
    });
    if !in_serve {
        return make(program);
    }
    // A failed scope launch must fail the spawn. Detached sessions alone inherit the service cgroup.
    let mut scoped = make(OsStr::new("systemd-run"));
    scoped
        .args(["--user", "--scope", "--quiet", "--collect", "--"])
        .arg(program);
    scoped
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::Path,
        time::{Duration, Instant},
    };

    /// Render a cgroup v2 entry, whose controllers field is empty.
    fn unified_cgroup(path: &str) -> String {
        ["0", "", path].join(":")
    }

    /// Seats start in a sibling scope even when the adapter itself runs detached.
    #[cfg(target_os = "linux")]
    #[test]
    fn spawn_adapter_leaves_the_serve_unit_cgroup() {
        let program = OsStr::new("seat-adapter");
        let mut wrapped = scope_spawn(
            program,
            &unified_cgroup("/user.slice/app.slice/pg-spawnd-serve.service"),
            |program| Command::new(program),
        );
        wrapped.args(["spawn", "--", "prompt with spaces"]);
        assert_eq!(wrapped.get_program(), "systemd-run");
        assert_eq!(
            wrapped.get_args().collect::<Vec<_>>(),
            [
                "--user",
                "--scope",
                "--quiet",
                "--collect",
                "--",
                "seat-adapter",
                "spawn",
                "--",
                "prompt with spaces",
            ]
        );
        let standalone = scope_spawn(
            program,
            &unified_cgroup("/user.slice/session.scope"),
            |program| Command::new(program),
        );
        assert_eq!(standalone.get_program(), "seat-adapter");
    }

    /// Native review commands retain checkout and host settings when entering a scope.
    #[test]
    fn scoped_spawn_preserves_review_command_settings() {
        let checkout = tempfile::tempdir().unwrap();
        let scoped = scope_spawn(
            OsStr::new("seat-adapter"),
            &unified_cgroup("/pg-spawnd-serve.service"),
            |program| {
                let mut command = Command::new(program);
                command
                    .current_dir(checkout.path())
                    .env("PLANGRAPH_HOST", "fixture")
                    .env_remove("PLANGRAPH_PLACED_HOST");
                command
            },
        );
        assert_eq!(scoped.get_program(), "systemd-run");
        assert_eq!(scoped.get_current_dir(), Some(checkout.path()));
        assert!(scoped
            .get_envs()
            .any(|(name, value)| name == "PLANGRAPH_HOST"
                && value.is_some_and(|value| value == "fixture")));
        assert!(scoped
            .get_envs()
            .any(|(name, value)| name == "PLANGRAPH_PLACED_HOST" && value.is_none()));
    }

    /// Run explicitly on a host with a systemd user manager and delegated scopes.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires a systemd user manager"]
    fn seat_supervisor_survives_service_restart() {
        const READY: &str = "PG_TEST_SCOPE_RESTART_PID_FILE";
        const TEST: &str = "adapter::scope::tests::seat_supervisor_survives_service_restart";
        if let Some(path) = std::env::var_os(READY) {
            let path = Path::new(&path);
            if path.exists() {
                // The restarted fixture service does not launch another seat.
                std::thread::park_timeout(Duration::from_secs(30));
                return;
            }
            let mut child = scope_spawn(
                OsStr::new("sleep"),
                &unified_cgroup("/pg-spawnd-serve.service"),
                |program| Command::new(program),
            )
            .arg("60")
            .spawn()
            .unwrap();
            std::fs::write(path, child.id().to_string()).unwrap();
            let _ = child.wait();
            return;
        }

        struct Unit(String);
        impl Drop for Unit {
            fn drop(&mut self) {
                let _ = Command::new("systemctl")
                    .args(["--user", "stop", &self.0])
                    .output();
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let ready = temp.path().join("scope.pid");
        let unit = Unit(format!("pg-scope-test-{}.service", std::process::id()));
        let output = Command::new("systemd-run")
            .args([
                "--user",
                "--collect",
                "--quiet",
                "--property=KillMode=control-group",
            ])
            .arg(format!("--unit={}", unit.0))
            .arg(format!("--setenv={READY}={}", ready.display()))
            .arg(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", TEST])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        let (pid, scope) = loop {
            if let Some((pid, scope)) = (|| {
                let pid: u32 = std::fs::read_to_string(&ready).ok()?.parse().ok()?;
                let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
                let scope = cgroup.lines().find_map(|line| {
                    let unit = line.rsplit('/').next()?;
                    unit.ends_with(".scope").then(|| Unit(unit.into()))
                })?;
                Some((pid, scope))
            })() {
                break (pid, scope);
            }
            assert!(
                Instant::now() < deadline,
                "seat did not enter its own scope"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        let proc = Path::new("/proc");
        let start = pg_worker_core::run::group_unix::proc_start_time(proc, pid).unwrap();
        assert!(Command::new("systemctl")
            .args(["--user", "restart", &unit.0])
            .status()
            .unwrap()
            .success());
        assert_eq!(
            pg_worker_core::run::group_unix::proc_start_time(proc, pid),
            Some(start)
        );
        drop(scope);
    }
}
