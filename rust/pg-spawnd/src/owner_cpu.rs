//! `pg-spawnd host owner-cpu`: the owner's core limit on a WSL workstation.
use std::io::Write;

#[cfg(not(target_os = "linux"))]
pub(crate) fn execute(_: &[&str], _: &mut dyn Write) -> Result<(), String> {
    Err("owner-cpu requires Linux".into())
}

#[cfg(target_os = "linux")]
pub(crate) fn execute(args: &[&str], out: &mut dyn Write) -> Result<(), String> {
    linux::execute(args, out)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::Write;
    use pg_worker_core::cpu_budget::{runtime_dir, Clock, FILE_NAME};
    use pg_worker_core::cpu_sweep::LinuxAffinity;
    use pg_worker_core::cpu_watch::{status, Account, Mode, Paths, Watcher, MODE_ENV};
    use pg_worker_core::owner_idle::Probe;
    use pg_worker_core::wsl::windows_powershell;
    use std::{
        os::{
            linux::net::SocketAddrExt,
            unix::net::{SocketAddr, UnixDatagram},
        },
        path::PathBuf,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    const TICK: Duration = Duration::from_millis(500);
    const USAGE: &str = "Usage: pg-spawnd host owner-cpu <watch|status|failsafe|release>";

    fn path_from(key: &str, default: impl FnOnce() -> PathBuf) -> PathBuf {
        std::env::var_os(key)
            .filter(|value| !value.is_empty())
            .map_or_else(default, PathBuf::from)
    }

    fn paths() -> Result<Paths, String> {
        let state = std::env::var_os("XDG_STATE_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
            })
            .ok_or("owner-cpu needs XDG_STATE_HOME or HOME")?;
        Ok(Paths {
            budget: runtime_dir()
                .ok_or("owner-cpu has no runtime directory")?
                .join(FILE_NAME),
            record: state.join("plangraph/owner-cpu.json"),
            proc: path_from("PG_OWNER_CPU_PROC", || "/proc".into()),
            online: path_from("PG_OWNER_CPU_ONLINE", || {
                "/sys/devices/system/cpu/online".into()
            }),
        })
    }

    fn account() -> Result<Account<LinuxAffinity>, String> {
        Ok(Account {
            paths: paths()?,
            // SAFETY: getuid has no preconditions and cannot fail.
            uid: unsafe { libc::getuid() },
            affinity: LinuxAffinity,
        })
    }

    fn mode() -> Result<Mode, String> {
        Mode::parse(std::env::var(MODE_ENV).ok().as_deref())
    }

    pub(super) fn execute(args: &[&str], out: &mut dyn Write) -> Result<(), String> {
        let line = match args {
            ["watch"] => return watch(out),
            ["status"] => status(&paths()?),
            ["failsafe"] => account()?.failsafe()?,
            ["release"] => account()?.release()?,
            _ => return Err(USAGE.into()),
        };
        writeln!(out, "{line}").map_err(|error| error.to_string())
    }

    /// Run until the service manager stops the process.
    fn watch(out: &mut dyn Write) -> Result<(), String> {
        let mode = mode();
        let mut lines = Vec::new();
        let started = Watcher::start(mode.clone(), account()?, &mut lines);
        print(out, &lines)?;
        let mut watcher = started?;
        let mode = mode?;
        let mut ready = false;
        let program = path_from("PG_OWNER_CPU_PROBE", windows_powershell);
        let mut probe = (mode != Mode::Off).then(|| Probe::powershell(program));
        let started = Instant::now();
        loop {
            let now = Clock {
                mono: started.elapsed(),
                wall: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default(),
            };
            let samples = probe.as_mut().map_or_else(Vec::new, |p| p.poll(now.mono));
            let step = watcher.step(now, &samples)?;
            if let Some(probe) = probe.as_mut().filter(|_| step.restart_probe) {
                probe.restart();
            }
            print(out, &step.lines)?;
            if !ready {
                if !watcher.complete() {
                    return Err("owner-cpu: the first step left threads wide".into());
                }
                notify("READY=1")?;
                ready = true;
            }
            notify("WATCHDOG=1")?;
            std::thread::sleep(TICK);
        }
    }

    fn print(out: &mut dyn Write, lines: &[String]) -> Result<(), String> {
        for line in lines {
            writeln!(out, "{line}").map_err(|error| error.to_string())?;
        }
        out.flush().map_err(|error| error.to_string())
    }

    /// Tell systemd about readiness and liveness when it asked for that.
    fn notify(state: &str) -> Result<(), String> {
        let Some(socket) = std::env::var_os("NOTIFY_SOCKET") else {
            return Ok(());
        };
        let bytes = socket.as_encoded_bytes();
        let address = match bytes.strip_prefix(b"@") {
            Some(name) => SocketAddr::from_abstract_name(name),
            None => SocketAddr::from_pathname(&socket),
        };
        address
            .and_then(|address| UnixDatagram::unbound()?.send_to_addr(state.as_bytes(), &address))
            .map(drop)
            .map_err(|error| format!("NOTIFY_SOCKET: {error}"))
    }
}
