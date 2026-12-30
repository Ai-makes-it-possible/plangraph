//! One SSH exchange with another host: the command that asks for its inventory and what comes
//! of running it.
use super::agent_view_journal::keep;
use super::agent_view_projection::unavailable;
use super::agent_view_remote::{dated, quote, response_with_registry};
use pg_worker_core::host_command::{self, wsl_exec};
use pg_worker_core::hosts::HostRegistry;
use pg_worker_core::settings_receipt::SSH_OPTION;
use serde_json::{json, Value};
use std::{
    io::{self, Read, Write},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// How long the rest of a failed program's stderr is waited for after it ended.
const STDERR_WAIT: Duration = Duration::from_millis(500);

/// What the journal gets about a failed exchange: what happened and the text that came with it.
pub(super) type Note = Option<(String, String)>;

/// The command that asks one host for its inventory, and what it reads on stdin. A host behind
/// a Windows SSH server (`wsl_distro`) has no POSIX shell there: as for the status probes,
/// `wsl.exe --exec` starts the step runner of the guest, which takes the directory, the
/// environment file and the arguments as a JSON plan. Any other host gets one shell line.
fn request(
    ssh: &str,
    config: &Value,
    timeout: Duration,
    receipts: bool,
) -> io::Result<(Command, Option<String>)> {
    let Some(src) = config["spawner_src"].as_str() else {
        return Err(io::Error::other("no spawner_src"));
    };
    let env_file = config["env_file"].as_str();
    let state = config["state_dir"].as_str().filter(|s| !s.is_empty());
    // The other host keeps its measurement within the time that this collector waits.
    let waits = timeout.as_secs().max(1).to_string();
    let mut command = host_command::ssh(ssh)?;
    if config["wsl_distro"].is_null() {
        let mut line = format!("cd {} && ", quote(src));
        if let Some(env) = env_file {
            line += &format!("set -a && . {} && set +a && ", quote(env));
        }
        line += &format!("PLANGRAPH_AGENTS_TIMEOUT_S={waits} ");
        line += "pg-spawnd agents-view --json --local";
        if receipts {
            line += " ";
            line += SSH_OPTION;
        }
        if let Some(state) = state {
            line += &format!(" --state {}", quote(state));
        }
        command.arg(line);
        return Ok((command, None));
    }
    // A value of the wrong type becomes the empty text, which the helper refuses.
    let distro = config["wsl_distro"].as_str().unwrap_or_default();
    let path = Some(&config["env"]["PATH"])
        .filter(|path| !path.is_null())
        .map(|path| path.as_str().unwrap_or_default());
    // The guest ends by itself at the time this collector waits, also while the step runner
    // still reads the environment file.
    command
        .args(wsl_exec(distro, path)?)
        .args(["/usr/bin/timeout", "--signal=KILL", &waits])
        .args(["pg-spawnd", "steps"]);
    // The step is the program of the step runner itself, whatever PATH the environment file sets.
    let mut argv = vec!["/proc/self/exe", "agents-view", "--json", "--local"];
    if receipts {
        argv.push(SSH_OPTION);
    }
    argv.extend(state.into_iter().flat_map(|state| ["--state", state]));
    let mut env = json!({"PLANGRAPH_AGENTS_TIMEOUT_S":waits});
    // Set again after the environment file: the tools of the measurement are the entry's.
    if let Some(path) = path {
        env["PATH"] = json!(path);
    }
    let plan = json!({"cwd":src,"env_file":env_file,"host_env_defaults":path.is_some(),
        "steps":[{"argv":argv,"env":env}]});
    Ok((command, Some(plan.to_string())))
}
/// Ask for private readings when they can be bound to the registry. Older peers can omit them.
pub(super) fn ask(
    host: &str,
    ssh: &str,
    config: &Value,
    timeout: Duration,
    registry: Option<&HostRegistry>,
) -> (Value, Note, Duration) {
    let start = Instant::now();
    let first = ask_once(host, ssh, config, timeout, registry, registry.is_some());
    let left = timeout.saturating_sub(start.elapsed());
    if registry.is_some()
        && !left.is_zero()
        && first.0["reason"] == "invalid_response"
        && first.1.as_ref().is_some_and(|(_, text)| {
            text.lines()
                .any(|line| line.trim() == "unknown or duplicate flag")
        })
    {
        let elapsed = start.elapsed();
        let (answer, note, ran) = ask_once(host, ssh, config, left, None, false);
        return (answer, note, elapsed + ran);
    }
    first
}

/// Run one exchange and return how long SSH took, excluding any wait for its messages.
fn ask_once(
    host: &str,
    ssh: &str,
    config: &Value,
    timeout: Duration,
    registry: Option<&HostRegistry>,
    receipts: bool,
) -> (Value, Note, Duration) {
    let start = Instant::now();
    let failed = |reason, event: &str, text: String| {
        let note = Some((event.to_owned(), text));
        (unavailable(host, reason), note, start.elapsed())
    };
    let (mut command, input) = match request(ssh, config, timeout, receipts) {
        Ok(request) => request,
        Err(error) => {
            return failed("invalid_response", "no command for it", error.to_string());
        }
    };
    let stdin = match input {
        Some(_) => Stdio::piped(),
        None => Stdio::null(),
    };
    command.stdin(stdin).stdout(Stdio::piped());
    let mut child = match command.stderr(Stdio::piped()).spawn() {
        Ok(child) => child,
        Err(error) => {
            return failed("ssh_failed", "ssh did not start", error.to_string());
        }
    };
    if let (Some(plan), Some(mut pipe)) = (input, child.stdin.take()) {
        // A host that stops reading must not outlast the time limit: write from a thread.
        thread::spawn(move || {
            let _ = pipe.write_all(plan.as_bytes());
        });
    }
    let stderr = keep(child.stderr.take().expect("piped stderr"));
    let mut stdout = child.stdout.take().expect("piped stdout");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = vec![];
        let result = stdout.read_to_end(&mut bytes);
        let _ = tx.send((result, bytes));
    });
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let ran = start.elapsed();
                if !status.success() {
                    // 255 is the failure of ssh itself, other codes are the remote program's:
                    // 124 and 137 are what `timeout` there gives for a program it ended.
                    let reason = match status.code() {
                        Some(255) => "ssh_failed",
                        Some(124 | 137) => "timeout",
                        _ => "invalid_response",
                    };
                    let wait = timeout.saturating_sub(start.elapsed()).min(STDERR_WAIT);
                    let note = Some((status.to_string(), stderr.text(wait)));
                    return (unavailable(host, reason), note, ran);
                }
                let answer = match rx.recv_timeout(timeout.saturating_sub(start.elapsed())) {
                    Ok((Ok(_), bytes)) => dated(response_with_registry(host, &bytes, registry)),
                    _ => unavailable(host, "timeout"),
                };
                return (answer, None, ran);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return (unavailable(host, "invalid_response"), None, start.elapsed());
            }
            _ if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return (unavailable(host, "timeout"), None, start.elapsed());
            }
            _ => thread::sleep(Duration::from_millis(5)),
        }
    }
}
