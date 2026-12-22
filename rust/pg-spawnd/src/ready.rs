//! `ready`: can the serving daemon launch? The checks run in the daemon's own process
//! environment, and the reply carries check names and states only, never a path, URL or key.

use serde_json::{json, Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

const HARNESSES: [&str; 4] = ["claude", "codex", "agy", "opencode"];
/// Fits, with the client's own start, inside the watchdog's 60 s preflight.
const ADAPTER_BUDGET: Duration = Duration::from_secs(20);
const REPLY_BUDGET: Duration = Duration::from_secs(30);
pub(crate) const VERSION: &str = concat!("pg-spawnd ", env!("CARGO_PKG_VERSION"));

/// The daemon's answer to a readiness request.
pub(crate) fn report(state: &Path) -> Value {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let mut checks = Map::new();
    checks.insert("binary".into(), binary().into());
    checks.insert("state".into(), writable(state).into());
    checks.insert("adapter".into(), adapter().into());
    let path = search_path(&home);
    for name in HARNESSES {
        checks.insert(name.into(), harness(name, &path).into());
    }
    checks.insert(
        "gateway".into(),
        crate::gateway_witness::settings_status().into(),
    );
    let ready = checks.values().all(|status| status == "ok");
    json!({
        "status": if ready { "ready" } else { "unready" },
        "version": VERSION,
        "checks": checks,
    })
}

/// An unlinked executable means a newer daemon is installed than the one serving.
fn binary() -> &'static str {
    match std::fs::read_link("/proc/self/exe") {
        Ok(path) if path.to_string_lossy().ends_with(" (deleted)") => "stale",
        _ => "ok",
    }
}

fn writable(state: &Path) -> &'static str {
    let probe = state.join(format!(".ready-{}", std::process::id()));
    let written = std::fs::create_dir_all(state).and_then(|()| std::fs::write(&probe, b""));
    let _ = std::fs::remove_file(&probe);
    if written.is_ok() {
        "ok"
    } else {
        "unwritable"
    }
}

/// `--help` imports the adapter and starts nothing.
fn adapter() -> &'static str {
    let answered = crate::adapter::command(false).and_then(|mut command| {
        command.arg("--help");
        crate::adapter::run_command(command, ADAPTER_BUDGET)
    });
    match answered {
        Ok((0, ..)) => "ok",
        _ => "failed",
    }
}

/// The PATH a launch gets, followed by the user's own tool directory.
fn search_path(home: &Path) -> String {
    #[cfg(target_os = "linux")]
    let path = pg_spawnd::session::launch_path(home);
    #[cfg(not(target_os = "linux"))]
    let path = std::env::var("PATH").unwrap_or_default();
    format!("{path}:{}", home.join(".local/bin").display())
}

fn harness(name: &str, path: &str) -> &'static str {
    let configured = std::env::var(format!("PLANGRAPH_{}_BIN", name.to_uppercase()))
        .ok()
        .filter(|value| !value.is_empty());
    let program = configured.as_deref().unwrap_or(name);
    if pg_worker_core::env_check::find_cli(program, Some(path.as_ref())).is_some() {
        "ok"
    } else {
        "missing"
    }
}

/// `pg-spawnd ready [--socket PATH]`: exit 0 when ready, 1 when unready and 2 when no daemon
/// answers.
pub(crate) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let socket = match args {
        [] => None,
        [flag, path] if flag == "--socket" => Some(path.as_str()),
        _ => return Err("usage: pg-spawnd ready [--socket PATH]".into()),
    };
    let reply = match ask(socket) {
        Ok(reply) => reply,
        Err(error) => {
            eprintln!("no ready daemon: {error}");
            std::process::exit(2);
        }
    };
    writeln!(out, "{reply}")
        .and_then(|()| out.flush())
        .map_err(|error| error.to_string())?;
    if reply["status"] != "ready" {
        let failed: Vec<_> = reply["checks"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, status)| *status != "ok")
            .map(|(name, status)| format!("{name}={}", status.as_str().unwrap_or("?")))
            .collect();
        eprintln!("unready: {}", failed.join(","));
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(unix)]
fn ask(socket: Option<&str>) -> Result<Value, String> {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixStream;

    // A non-login ssh or timer environment may not name the runtime directory.
    let socket = match socket {
        None if std::env::var_os("XDG_RUNTIME_DIR").is_none_or(|dir| dir.is_empty()) => {
            PathBuf::from(format!("/run/user/{}/plangraph/spawnd.sock", unsafe {
                libc::geteuid()
            }))
        }
        socket => crate::transport_unix::resolve_socket_path(socket)?,
    };
    let failed = |error: std::io::Error| error.to_string();
    let mut stream = UnixStream::connect(&socket).map_err(failed)?;
    stream
        .set_read_timeout(Some(REPLY_BUDGET))
        .map_err(failed)?;
    stream
        .set_write_timeout(Some(REPLY_BUDGET))
        .map_err(failed)?;
    let mut replies = BufReader::new(stream.try_clone().map_err(failed)?).lines();
    let mut send = |message: Value| writeln!(stream, "{message}").map_err(failed);
    let mut receive = |id: u64| loop {
        let line = replies
            .next()
            .ok_or("the daemon closed the connection")?
            .map_err(failed)?;
        let message: Value = serde_json::from_str(&line).map_err(|error| error.to_string())?;
        if message["id"] == id {
            return Ok::<_, String>(message);
        }
    };
    send(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},
        "clientInfo":{"name":"pg-spawnd-ready","version":env!("CARGO_PKG_VERSION")}}}),
    )?;
    receive(1)?;
    send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
    send(
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
        "name":"plangraph_agent_health","arguments":{"readiness":true}}}),
    )?;
    let message = receive(2)?;
    let reply: Value = message["result"]["content"][0]["text"]
        .as_str()
        .and_then(|text| serde_json::from_str(text).ok())
        .ok_or("the daemon sent no readiness reply")?;
    // A daemon from before this check answers with its health line.
    if reply["checks"].is_object() {
        Ok(reply)
    } else {
        Err("the serving daemon does not answer readiness".into())
    }
}

#[cfg(not(unix))]
fn ask(_socket: Option<&str>) -> Result<Value, String> {
    Err("readiness needs the daemon's Unix socket".into())
}
