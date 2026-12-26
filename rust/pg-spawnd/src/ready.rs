//! `ready`: can the serving daemon launch the legs of its computer? The checks run in the
//! daemon's own process environment, and the reply carries check names and states only, never a
//! path, URL or key. A harness or the gateway that the computer's registry entry does not list as
//! served is `not_used`. The `ready` client adds the process id of the daemon it reached.

use pg_worker_core::hosts::{Harness, Serves};
use pg_worker_core::readiness_receipt::passes;
use serde_json::{json, Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

const NOT_USED: &str = "not_used";
/// Both fit, with the SSH connect, inside the watchdog's 16 s readiness exchange.
const ADAPTER_BUDGET: Duration = Duration::from_secs(8);
#[cfg(unix)]
const DEADLINE: Duration = Duration::from_secs(10);
pub(crate) const VERSION: &str = concat!("pg-spawnd ", env!("CARGO_PKG_VERSION"));

/// The daemon's answer to a readiness request.
pub(crate) fn report(state: &Path) -> Value {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let mut checks = Map::new();
    checks.insert("binary".into(), binary().into());
    checks.insert("state".into(), writable(state).into());
    checks.insert("adapter".into(), adapter(state).into());
    let path = search_path(&home);
    let serves = serves();
    for served in Harness::ALL {
        let name = served.name();
        let state = if serves
            .as_ref()
            .is_none_or(|serves| serves.harnesses.contains(&served))
        {
            harness(name, &home, &path)
        } else {
            NOT_USED
        };
        checks.insert(name.into(), state.into());
    }
    let gateway = if serves.as_ref().is_none_or(|serves| serves.gateway) {
        crate::gateway_witness::settings_status()
    } else {
        NOT_USED
    };
    checks.insert("gateway".into(), gateway.into());
    let ready = checks
        .iter()
        .all(|(name, state)| state.as_str().is_some_and(|state| passes(name, state)));
    json!({
        "status": if ready { "ready" } else { "unready" },
        "version": VERSION,
        "checks": checks,
    })
}

/// What this computer's own registry entry says it serves, read at each request. Without the
/// field, or without a registry that can be read, everything is required.
fn serves() -> Option<Serves> {
    let registry = crate::worker_liveness::registry().ok()?;
    registry.self_host().serves.clone()
}

/// An unlinked executable means a newer daemon is installed than the one serving.
fn binary() -> &'static str {
    match std::fs::read_link("/proc/self/exe") {
        Ok(path) if path.to_string_lossy().ends_with(" (deleted)") => "stale",
        _ => "ok",
    }
}

fn writable(state: &Path) -> &'static str {
    // A fresh exclusive name, removed only because this call created it.
    let written = std::fs::create_dir_all(state)
        .and_then(|()| {
            tempfile::Builder::new()
                .prefix(".ready-")
                .tempfile_in(state)
        })
        .and_then(|mut probe| probe.write_all(b"ready"));
    if written.is_ok() {
        "ok"
    } else {
        "unwritable"
    }
}

/// Would a launch start? The route adapter answers its help and the launch adapter a spawn runs
/// is asked by its own rule; neither starts a run.
fn adapter(state: &Path) -> &'static str {
    let launch = crate::launch::LaunchAdapter::from_env();
    let (route, launch) = std::thread::scope(|scope| {
        let route = scope.spawn(|| {
            crate::adapter::command(false)
                .and_then(|mut command| {
                    command.arg("--help");
                    crate::adapter::run_probe(command, ADAPTER_BUDGET)
                })
                .is_ok_and(|(code, ..)| code == 0)
        });
        let launch = launch.answers(state, ADAPTER_BUDGET);
        (route.join().unwrap_or(false), launch)
    });
    if route && launch {
        "ok"
    } else {
        "failed"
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

fn harness(name: &str, home: &Path, path: &str) -> &'static str {
    let configured = std::env::var(format!("PLANGRAPH_{}_BIN", name.to_uppercase()))
        .ok()
        .filter(|value| !value.is_empty());
    // A launch refuses a configured override that is not absolute once `~` is expanded.
    let program = match &configured {
        Some(value) => {
            let value = Path::new(value);
            let program = value
                .strip_prefix("~")
                .map_or_else(|_| value.to_owned(), |rest| home.join(rest));
            program.is_absolute().then_some(program)
        }
        None => Some(PathBuf::from(name)),
    };
    let found = program
        .as_deref()
        .and_then(Path::to_str)
        .and_then(|program| pg_worker_core::env_check::find_cli(program, Some(path.as_ref())));
    if found.is_some() {
        "ok"
    } else {
        "missing"
    }
}

/// `pg-spawnd ready [--socket PATH] [--receipt]`: exit 0 when ready, 1 when unready and 2 when no
/// daemon answers. Each outcome prints a receipt; a daemon that did not answer is `absent`.
/// `--receipt` exits 0 for every printed receipt, so that over SSH any other status means that
/// the connection failed.
pub(crate) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let (receipt, args) = match args {
        [rest @ .., flag] if flag == "--receipt" => (true, rest),
        _ => (false, args),
    };
    let socket = match args {
        [] => None,
        [flag, path] if flag == "--socket" => Some(path.as_str()),
        _ => return Err("usage: pg-spawnd ready [--socket PATH] [--receipt]".into()),
    };
    let reply = match ask(socket) {
        Ok(reply) => reply,
        Err(error) => {
            eprintln!("no ready daemon: {error}");
            writeln!(
                out,
                "{}",
                json!({"status":"absent","checks":{"daemon":"absent"}})
            )
            .and_then(|()| out.flush())
            .map_err(|error| error.to_string())?;
            if receipt {
                return Ok(());
            }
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
            .filter(|(name, state)| !state.as_str().is_some_and(|state| passes(name, state)))
            .map(|(name, status)| format!("{name}={}", status.as_str().unwrap_or("?")))
            .collect();
        eprintln!("unready: {}", failed.join(","));
        if !receipt {
            std::process::exit(1);
        }
    }
    Ok(())
}

/// One deadline covers connect, every write and every read together.
#[cfg(unix)]
fn ask(socket: Option<&str>) -> Result<Value, String> {
    // A non-login ssh or timer environment may not name the runtime directory.
    let socket = match socket {
        None if std::env::var_os("XDG_RUNTIME_DIR").is_none_or(|dir| dir.is_empty()) => {
            PathBuf::from(format!("/run/user/{}/plangraph/spawnd.sock", unsafe {
                libc::geteuid()
            }))
        }
        socket => crate::transport_unix::resolve_socket_path(socket)?,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(|error| error.to_string())?;
    runtime.block_on(async {
        tokio::time::timeout(DEADLINE, exchange(&socket))
            .await
            .map_err(|_| "the daemon did not answer in time".to_owned())?
    })
}

#[cfg(unix)]
/// The readiness reply of the daemon behind `socket`, with the process that serves it.
async fn exchange(socket: &Path) -> Result<Value, String> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let failed = |error: std::io::Error| error.to_string();
    let stream = crate::transport_unix::connect(socket).await?;
    // The process that serves the socket, as the kernel knows it: no reply can claim another.
    let serving = stream.peer_cred().map_err(failed)?.pid();
    let (read, mut write) = stream.into_split();
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},
        "clientInfo":{"name":"pg-spawnd-ready","version":env!("CARGO_PKG_VERSION")}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
        "name":"plangraph_agent_health","arguments":{"readiness":true}}}),
    ];
    let mut replies = BufReader::new(read).lines();
    let mut message = Value::Null;
    for request in requests {
        write
            .write_all(format!("{request}\n").as_bytes())
            .await
            .map_err(failed)?;
        if request["id"].is_null() {
            continue;
        }
        loop {
            let line = replies
                .next_line()
                .await
                .map_err(failed)?
                .ok_or("the daemon closed the connection")?;
            message = serde_json::from_str(&line).map_err(|error| error.to_string())?;
            if message["id"] == request["id"] {
                break;
            }
        }
    }
    let mut reply: Value = message["result"]["content"][0]["text"]
        .as_str()
        .and_then(|text| serde_json::from_str(text).ok())
        .ok_or("the daemon sent no readiness reply")?;
    // A daemon from before this check answers with its health line.
    if reply["checks"].is_object() {
        reply["pid"] = json!(serving);
        Ok(reply)
    } else {
        Err("the serving daemon does not answer readiness".into())
    }
}

#[cfg(not(unix))]
fn ask(_socket: Option<&str>) -> Result<Value, String> {
    Err("readiness needs the daemon's Unix socket".into())
}
