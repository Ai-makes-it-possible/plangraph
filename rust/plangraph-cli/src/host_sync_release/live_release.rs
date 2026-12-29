//! Release-time checks and restart for the separately provisioned owner web service.
use super::{
    has_shipped_unit_file, installed, main_pid, main_pid_within, output, process, rest,
    restart_plan, running, shipped, systemctl_within, unit_dir, wait, Command, Limit, Manifest,
    QUERY_LIMIT,
};
use crate::atomic;
use crate::deploy_manifest::systemd::enabled;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    ops::ControlFlow,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};

pub(in crate::host_sync::release) const OWNER_WEB: &str = "pg-owner-web.service";

/// Report every running installed user service that still executes a replaced file.
pub(in crate::host_sync::release) fn check(manifest: &Manifest, home: &Path) -> io::Result<()> {
    let dir = unit_dir(home);
    if !has_shipped_unit_file(manifest, &dir, true).map_err(io::Error::other)? {
        return Ok(());
    }
    let mut findings = Vec::new();
    for unit in running().map_err(io::Error::other)? {
        if !shipped(manifest, &unit, true) || !installed(&dir, &unit) {
            continue;
        }
        let observed = main_pid(&unit).and_then(|pid| {
            if pid == 0 {
                Ok(None)
            } else {
                process::replaced(pid, home, manifest)
            }
        });
        match observed {
            Ok(Some((_, reason))) | Err(reason) => findings.push(format!("{unit}: {reason}")),
            Ok(None) => {}
        }
    }
    if findings.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(findings.join("; ")))
    }
}

/// Restart a running owner web whose executable was replaced.
pub(in crate::host_sync::release) fn restart(
    home: &Path,
    before_restart: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    if !stale(home)? {
        return Ok(());
    }
    if !owner_enabled().map_err(not_live)? {
        return Err(not_live("running a replaced executable while disabled"));
    }
    let mut pending = Pending::new(&binary(home)).map_err(not_live)?;
    restart_and_wait(home, "try-restart", || {
        pending.save(home)?;
        before_restart()
    })?;
    pending.ready = true;
    pending.save(home).map_err(not_live)?;
    println!("RESTARTED {OWNER_WEB}");
    Ok(())
}

fn stale(home: &Path) -> io::Result<bool> {
    Ok(running_pid(home)?.is_some_and(|pid| !process::executes(pid, &binary(home))))
}

fn running_pid(home: &Path) -> io::Result<Option<u32>> {
    if !installed(&unit_dir(home), OWNER_WEB) || !running().map_err(not_live)?.contains(OWNER_WEB) {
        return Ok(None);
    }
    main_pid(OWNER_WEB).map(Some).map_err(not_live)
}

/// Honor an explicit process-inventory restart through the same window and readiness check.
pub(in crate::host_sync::release) fn restart_requested(home: &Path) -> io::Result<()> {
    if running_pid(home)?.is_none() || !owner_enabled().map_err(not_live)? {
        return Err(not_live("restart requires an enabled, running unit"));
    }
    restart_and_wait(home, "try-restart", || Ok(()))
}

/// A receipt can be reused only while the owner web has no outstanding restart.
pub(in crate::host_sync::release) fn check_receipted(home: &Path) -> io::Result<()> {
    if stale(home)? {
        return Err(not_live("running a replaced executable"));
    }
    if !installed(&unit_dir(home), OWNER_WEB) {
        return Ok(());
    }
    let Some(pending) = Pending::read(home).map_err(not_live)? else {
        return Ok(());
    };
    if !pending.satisfied(home).map_err(not_live)? && owner_enabled().map_err(not_live)? {
        return Err(not_live("a previous activation still requires a restart"));
    }
    Ok(())
}

/// Read an installed unit's enabled state, including valid nonzero disabled replies.
fn owner_enabled() -> io::Result<bool> {
    let mut command = Command::new("systemctl");
    command.args(["--user", "is-enabled", OWNER_WEB]);
    let reply = output(&mut command, QUERY_LIMIT).map_err(io::Error::other)?;
    let state = String::from_utf8_lossy(&reply.stdout);
    Ok(match state.trim() {
        "" => return Err(io::Error::other("cannot read unit enablement")),
        state => enabled(state),
    })
}

fn not_live(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("NOT LIVE {OWNER_WEB}: {error}"))
}

fn binary(home: &Path) -> PathBuf {
    super::binary_dir(home).join("plangraph")
}

/// Keep restart intent outside the restore journal. A first-upgrade parent can restore
/// files and delete that journal without having decoded the owner-web restart field.
#[derive(Deserialize, Serialize)]
struct Pending {
    executable: (u64, u64),
    ready: bool,
}

impl Pending {
    fn path(home: &Path) -> PathBuf {
        super::super::state_path(home).join("owner-web-restart.json")
    }

    fn new(binary: &Path) -> io::Result<Self> {
        let meta = binary.metadata()?;
        Ok(Self {
            executable: (meta.dev(), meta.ino()),
            ready: false,
        })
    }

    fn save(&self, home: &Path) -> io::Result<()> {
        atomic::write(&Self::path(home), &serde_json::to_vec(self)?)
    }

    fn read(home: &Path) -> io::Result<Option<Self>> {
        let path = Self::path(home);
        atomic::regular(&path)?;
        match fs::read(path) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn clear(home: &Path) -> io::Result<()> {
        match fs::remove_file(Self::path(home)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    fn satisfied(&self, home: &Path) -> io::Result<bool> {
        if !self.ready {
            return Ok(false);
        }
        match Self::new(&binary(home)) {
            Ok(installed) => Ok(self.executable == installed.executable),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// Recover before replacing files again, including when an older parent completed rollback.
pub(in crate::host_sync::release) fn resume(home: &Path) -> io::Result<()> {
    resume_with(home, || restore(home))
}

fn resume_with(home: &Path, restore: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let Some(pending) = Pending::read(home).map_err(not_live)? else {
        return Ok(());
    };
    if pending.satisfied(home).map_err(not_live)? {
        return Pending::clear(home).map_err(not_live);
    }
    restore()
}

/// Bring the previous service back on its restored binary and retire its restart obligation.
pub(in crate::host_sync::release) fn restore(home: &Path) -> io::Result<()> {
    if binary(home).is_file()
        && installed(&unit_dir(home), OWNER_WEB)
        && owner_enabled().map_err(not_live)?
    {
        restart_and_wait(home, "restart", || Ok(()))?;
    }
    Pending::clear(home).map_err(not_live)
}

/// Use the host-local minute at the restart boundary, as the systemd timer does.
fn restart_window() -> io::Result<()> {
    let minute = output(
        Command::new("date").env_remove("TZ").arg("+%M"),
        QUERY_LIMIT,
    )
    .map_err(not_live)?;
    let minute = std::str::from_utf8(&minute.stdout)
        .ok()
        .and_then(|value| value.trim().parse::<u8>().ok())
        .filter(|minute| *minute < 60)
        .filter(|_| minute.status.success())
        .ok_or_else(|| not_live("cannot read the current minute"))?;
    if !(6..58).contains(&minute) {
        return Err(not_live(
            "restart deferred during minutes :58–:05 local time",
        ));
    }
    Ok(())
}

/// Both activation and rollback wait for the process that actually serves the configured socket.
fn restart_and_wait(
    home: &Path,
    action: &str,
    before_restart: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    restart_window()?;
    let config = pg_worker_core::host_projection::config_dir(home).join("owner-web.toml");
    let socket = crate::owner_web::Config::load(&config, home)
        .map_err(not_live)?
        .socket;
    before_restart().map_err(not_live)?;
    restart_window()?;
    restart_plan::restart_owner_unit(action).map_err(not_live)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(not_live)?;
    let binary = binary(home);
    wait(&mut Limit::new(), |end| {
        if systemctl_within(&["is-failed", OWNER_WEB], rest(end)).is_ok() {
            return ControlFlow::Break(Err(not_live("systemd reports a failed unit")));
        }
        let result = (|| {
            let pid = main_pid_within(OWNER_WEB, rest(end))?;
            if !process::executes(pid, &binary) {
                return Err("has not started the installed program".to_owned());
            }
            runtime
                .block_on(socket_answers(
                    &socket,
                    pid,
                    rest(end).min(Duration::from_secs(2)),
                ))
                .map_err(|error| format!("owner web did not answer on its socket: {error}"))
        })();
        match result {
            Ok(()) => ControlFlow::Break(Ok(())),
            Err(error) => ControlFlow::Continue(Err(not_live(error))),
        }
    })
}

/// The server actively closes a connection from this non-proxy user. Verify the socket
/// peer's PID and wait for that close, which also works with the previous owner-web binary.
async fn socket_answers(socket: &Path, pid: u32, budget: Duration) -> io::Result<()> {
    tokio::time::timeout(budget, async {
        let stream = tokio::net::UnixStream::connect(socket).await?;
        if stream
            .peer_cred()?
            .pid()
            .and_then(|pid| u32::try_from(pid).ok())
            != Some(pid)
        {
            return Err(io::Error::other("socket belongs to a different process"));
        }
        loop {
            stream.readable().await?;
            match stream.try_read(&mut [0]) {
                Ok(0) => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
                Ok(_) => return Err(io::Error::other("unexpected data from the socket")),
            }
        }
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_sync::release::rollout::restore::Snapshot;
    use std::os::unix::net::UnixListener;

    #[test]
    fn rollback_by_a_previous_parent_leaves_an_owner_web_restart() {
        const FIXTURE_HOME: &str = "PLANGRAPH_TEST_OWNER_ROLLBACK_HOME";
        let Some(home) = std::env::var_os(FIXTURE_HOME) else {
            let dir = tempfile::tempdir().unwrap();
            let (_, module) = module_path!().split_once("::").unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .env(FIXTURE_HOME, dir.path())
                .env("HOME", dir.path())
                .env_remove("XDG_CONFIG_HOME")
                .env_remove("XDG_STATE_HOME")
                .args([
                    "--exact",
                    &format!("{module}::rollback_by_a_previous_parent_leaves_an_owner_web_restart"),
                ])
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout)
                        .contains("test result: ok. 1 passed;"),
                "{output:?}"
            );
            return;
        };
        let home = Path::new(&home);
        let git = |args: &[&str]| {
            let result = pg_worker_core::git_test_support::command(home)
                .args(args)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            String::from_utf8(result.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q"]);
        git(&["commit", "--allow-empty", "-qm", "old release"]);
        let old = git(&["rev-parse", "HEAD"]);
        git(&["commit", "--allow-empty", "-qm", "candidate release"]);
        let candidate = git(&["rev-parse", "HEAD"]);
        let binary = binary(home);
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::create_dir_all(super::super::super::state_path(home)).unwrap();
        atomic::write(&binary, b"old executable").unwrap();
        let journal = home.join("restore.json");
        let mut snapshot =
            Snapshot::start_release(&journal, home, home, false, &old, &candidate, None).unwrap();
        snapshot
            .capture_paths(std::slice::from_ref(&binary))
            .unwrap();
        atomic::write(&binary, b"candidate executable").unwrap();
        snapshot.capture_owner_web_restart().unwrap();
        let mut pending = Pending::new(&binary).unwrap();
        pending.ready = true;
        pending.save(home).unwrap();

        // Decode the fields an installed parent from before owner-web activation understands.
        let mut legacy: serde_json::Value =
            serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
        legacy.as_object_mut().unwrap().remove("restore_owner_web");
        fs::write(&journal, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let parent = Snapshot::load(&journal).unwrap().unwrap();
        parent.restore_release(home, home).unwrap();
        parent.finish().unwrap();
        assert!(!journal.exists());
        assert_eq!(git(&["rev-parse", "HEAD"]), old);
        assert_eq!(fs::read(&binary).unwrap(), b"old executable");

        let restarted = std::cell::Cell::new(false);
        resume_with(home, || {
            restarted.set(true);
            Pending::clear(home)
        })
        .unwrap();
        assert!(restarted.get());
        assert!(Pending::read(home).unwrap().is_none());
    }

    #[test]
    fn owner_web_readiness_requires_the_current_socket_peer_to_answer() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("owner.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let pid = std::process::id();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let probe = |pid, budget| runtime.block_on(socket_answers(&socket, pid, budget));
        assert_eq!(
            probe(pid, Duration::from_millis(50)).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(probe(pid + 1, Duration::from_secs(1))
            .unwrap_err()
            .to_string()
            .contains("different process"));
        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                drop(listener.accept().unwrap());
            }
        });
        probe(pid, Duration::from_secs(2)).unwrap();
        server.join().unwrap();
    }
}
