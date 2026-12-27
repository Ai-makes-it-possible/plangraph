//! Query the user manager and wait for a restarted service to run its installed binary.
use super::*;
pub(super) fn main_pid(unit: &str) -> Result<u32, String> {
    main_pid_within(unit, QUERY_LIMIT)
}

fn main_pid_within(unit: &str, limit: Duration) -> Result<u32, String> {
    Ok(
        systemctl_within(&["show", unit, "--property=MainPID"], limit)?
            .lines()
            .find_map(|line| line.strip_prefix("MainPID="))
            .and_then(|pid| pid.trim().parse().ok())
            .unwrap_or(0),
    )
}

pub(super) enum Settled {
    Live(Option<verdict::Answer>),
    /// A main process is there, but it is not current or not ready.
    Unready(String),
    /// No main process of the installed program, no daemon that answers, or an unknown state.
    Absent(String),
}

/// Wait for a restarted service to execute the installed file; the spawner also has to be ready.
/// `binary` is the installed program a restart has to bring up: until it does, the main process
/// may still be the manager's launcher. No query of the wait runs past `limit`.
pub(super) fn settle(
    unit: &str,
    binary: Option<&str>,
    home: &Path,
    manifest: &Manifest,
    restarts: bool,
    limit: &mut Limit,
) -> Settled {
    // A failed query leaves the state unknown: it is asked again while the limit lasts.
    wait(limit, |end| {
        let absent = |why: String| ControlFlow::Continue(Settled::Absent(why));
        let pid = match main_pid_within(unit, rest(end)) {
            Ok(0) => return absent("has no main process".to_owned()),
            Ok(pid) => pid,
            Err(why) => return absent(why),
        };
        let launching = binary.is_some_and(|binary| {
            fs::read_link(format!("/proc/{pid}/exe")).map_or(true, |exe| file_name(&exe) != binary)
        });
        match replaced(pid, home, manifest) {
            // It ended between the two readings, so nothing of it runs.
            Err(why) if !is_pid_alive(pid, None).unwrap_or(true) => absent(why),
            Err(why) | Ok(Some((_, why))) => ControlFlow::Continue(Settled::Unready(why)),
            Ok(None) if launching => absent("has not started the installed program".to_owned()),
            Ok(None) if unit != SPAWND => ControlFlow::Break(Settled::Live(None)),
            Ok(None) => match verdict::ready(home, pid, end, restarts) {
                Ok(answer) => ControlFlow::Break(Settled::Live(Some(answer))),
                Err(unready) if unready.absent => absent(unready.why),
                Err(unready) => ControlFlow::Break(Settled::Unready(unready.why)),
            },
        }
    })
}

pub(super) fn output(command: &mut Command, limit: Duration) -> Result<Output, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    pg_worker_core::host_command::capture(command.stdin(Stdio::null()), limit)
        .map_err(|error| format!("{program}: {error}"))
}

pub(super) fn systemctl(args: &[&str]) -> Result<String, String> {
    systemctl_within(args, QUERY_LIMIT)
}

pub(super) fn systemctl_within(args: &[&str], limit: Duration) -> Result<String, String> {
    let mut command = Command::new("systemctl");
    let reply = output(command.arg("--user").args(args), limit)?;
    if !reply.status.success() {
        return Err(format!(
            "systemctl --user {} {}",
            args.join(" "),
            reply.status
        ));
    }
    Ok(String::from_utf8_lossy(&reply.stdout).into_owned())
}
