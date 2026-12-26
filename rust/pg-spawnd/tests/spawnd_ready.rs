//! `pg-spawnd ready` answers from the serving daemon's own environment.
#![cfg(unix)]
#[path = "common/binary.rs"]
mod binary;
mod common;
#[path = "spawnd_ready/serves.rs"]
mod serves;
#[path = "../../test_support/python.rs"]
mod test_python;

use common::{create_private_dir, wait_connect, ChildGuard, TempDir};
use pg_worker_core::executable_test_support::{write_executable_with_mode, write_script};
use pg_worker_core::readiness_receipt::{parse, served_by, Receipt};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const HARNESSES: [&str; 4] = ["claude", "codex", "agy", "opencode"];

fn ready(home: &Path, socket: &Path) -> Output {
    ready_with(home, socket, &[])
}

fn ready_with(home: &Path, socket: &Path, flags: &[&str]) -> Output {
    let mut child = Command::new(binary::spawnd())
        .args(["ready", "--socket"])
        .arg(socket)
        .args(flags)
        .env_clear()
        .env("HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("ready ran past its deadline");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

fn answer(output: &Output, code: i32) -> serde_json::Value {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"))
}

struct Daemon {
    socket: PathBuf,
    child: ChildGuard,
}

/// A daemon command serving from `dir` with every launch input pointing at fixtures under `home`.
fn daemon(home: &Path, dir: &Path, codex: &str) -> Command {
    let tools = home.join("tools");
    let mut serve = Command::new(binary::spawnd());
    serve
        .args(["serve", "--socket"])
        .arg(dir.join("spawnd.sock"))
        .arg("--state")
        .arg(dir.join("state"))
        .env_clear()
        .env("HOME", home)
        .env("PATH", format!("{}:/usr/bin:/bin", tools.display()))
        .env("PG_SPAWND_ADAPTER", tools.join("adapter"))
        .env("PG_SPAWND_LAUNCH_CMD", tools.join("launch"))
        .env("OMNIROUTE_BASE_URL", "http://127.0.0.1:9/v1")
        .env("PLANGRAPH_CLAUDE_BIN", "~/tools/claude")
        .env("PLANGRAPH_CODEX_BIN", codex)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    serve
}

fn serve(mut command: Command, dir: &Path) -> Daemon {
    let socket = dir.join("spawnd.sock");
    let child = ChildGuard {
        child: command.spawn().unwrap(),
    };
    drop(wait_connect(&socket, Duration::from_secs(10)));
    Daemon { socket, child }
}

#[test]
fn spawnd_ready_checks_actual_launch_environment() {
    let tmp = TempDir::new();
    let home = tmp.path();
    let tools = home.join("tools");
    std::fs::create_dir(&tools).unwrap();
    for name in HARNESSES {
        write_script(&tools, name, "#!/bin/sh\nexit 0\n");
    }
    let helps = "#!/bin/sh\n[ \"$1\" = --help ]\n";
    write_script(&tools, "adapter", helps);
    write_script(&tools, "launch", helps);
    let config = home.join(".config/plangraph");
    std::fs::create_dir_all(&config).unwrap();
    let key = config.join("omniroute-mgmt.key");
    std::fs::write(&key, "fixture-credential\n").unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();

    let none = ready(home, &home.join("spawnd.sock"));
    assert_eq!(answer(&none, 2)["status"], "absent");
    let receipt = ready_with(home, &home.join("spawnd.sock"), &["--receipt"]);
    assert_eq!(answer(&receipt, 0)["status"], "absent");
    assert_eq!(parse(&receipt.stdout), Some(Receipt::Absent));

    let codex = tools.join("codex");
    let daemon = serve(daemon(home, home, codex.to_str().unwrap()), home);
    let state = home.join("state");
    std::fs::create_dir_all(&state).unwrap();
    // A file that already carries a probe-like name is not this probe's to remove.
    let kept = state.join(format!(".ready-{}", daemon.child.child.id()));
    std::fs::write(&kept, "kept").unwrap();
    let good = ready(home, &daemon.socket);
    let reply = answer(&good, 0);
    assert_eq!(reply["status"], "ready");
    // The watchdog and host sync read this receipt as complete.
    assert!(matches!(parse(&good.stdout), Some(Receipt::Ready { .. })));
    // It also names the process that served it, as the kernel knows that process.
    assert_eq!(served_by(&good.stdout), Some(daemon.child.child.id()));
    assert_eq!(
        reply["version"],
        concat!("pg-spawnd ", env!("CARGO_PKG_VERSION"))
    );
    for check in [
        "binary", "state", "adapter", "claude", "codex", "agy", "opencode", "gateway",
    ] {
        assert_eq!(reply["checks"][check], "ok", "{check}: {reply}");
    }
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "kept");
    let probes: Vec<_> = std::fs::read_dir(&state)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_string_lossy().contains(".ready-"))
        .collect();
    assert_eq!(probes, [kept]);

    // Another user's execute bit does not make a file runnable by the daemon.
    // Root may execute a file with any execute bit, so the case says nothing for uid 0.
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        let harness = |name: &str, mode| {
            write_executable_with_mode(tools.join(name), "#!/bin/sh\nexit 0\n", mode);
        };
        for name in ["claude", "agy"] {
            harness(name, 0o641);
        }
        let others = ready_with(home, &daemon.socket, &["--receipt"]);
        assert!(matches!(
            parse(&others.stdout),
            Some(Receipt::Unready { .. })
        ));
        let reply = answer(&others, 0);
        assert_eq!(reply["status"], "unready");
        for name in ["claude", "agy"] {
            assert_eq!(reply["checks"][name], "missing", "{reply}");
            harness(name, 0o755);
        }
    }

    // A blank token is not a credential.
    std::fs::write(&key, "\n").unwrap();
    let blank = ready(home, &daemon.socket);
    assert_eq!(answer(&blank, 1)["checks"]["gateway"], "no_credential");
    std::fs::write(&key, "fixture-credential\n").unwrap();

    // A launch refuses a relative override, even when its name is on PATH.
    let second = home.join("second");
    create_private_dir(&second).unwrap();
    let relative = serve(self::daemon(home, &second, "codex"), &second);
    let refused = ready(home, &relative.socket);
    assert_eq!(answer(&refused, 1)["checks"]["codex"], "missing");

    std::fs::remove_file(tools.join("codex")).unwrap();
    std::fs::remove_file(tools.join("launch")).unwrap();
    let bad = ready(home, &daemon.socket);
    let reply = answer(&bad, 1);
    assert_eq!(reply["status"], "unready");
    assert_eq!(reply["checks"]["codex"], "missing");
    assert_eq!(reply["checks"]["adapter"], "failed");
    let said = format!("{reply}{}", String::from_utf8_lossy(&bad.stderr));
    assert!(said.contains("codex=missing"), "{said}");
    for private in ["fixture-credential", "127.0.0.1", tools.to_str().unwrap()] {
        assert!(!said.contains(private), "{said}");
    }

    // The client applies the transport's folder check: a linked folder is refused.
    let link = home.join("link");
    std::os::unix::fs::symlink(&second, &link).unwrap();
    let linked = ready(home, &link.join("spawnd.sock"));
    assert_eq!(answer(&linked, 2)["status"], "absent");
    assert!(String::from_utf8_lossy(&linked.stderr).contains("symlink"));
}

/// Lines that keep arriving do not extend the one deadline of the exchange.
#[test]
fn spawnd_ready_has_one_deadline_for_the_exchange() {
    let tmp = TempDir::new();
    let socket = tmp.path().join("spawnd.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let chatter = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let deadline = Instant::now() + Duration::from_secs(40);
        while Instant::now() < deadline
            && writeln!(stream, r#"{{"jsonrpc":"2.0","method":"noise"}}"#).is_ok()
        {
            std::thread::sleep(Duration::from_millis(500));
        }
    });
    // The noise outlasts `ready`'s own deadline in this test, so only the client can end this.
    let output = ready(tmp.path(), &socket);
    assert_eq!(answer(&output, 2)["status"], "absent");
    assert!(String::from_utf8_lossy(&output.stderr).contains("in time"));
    chatter.join().unwrap();
}

/// The plangraph package linked into `dir`, with the spawner's modules linked one by one.
fn installation(source: &Path, dir: &Path) {
    let link = |from: &Path, into: &Path| {
        for entry in std::fs::read_dir(from).unwrap() {
            let name = entry.unwrap().file_name();
            if name != "__pycache__" && name != "spawner" {
                std::os::unix::fs::symlink(from.join(&name), into.join(&name)).unwrap();
            }
        }
    };
    std::fs::create_dir_all(dir.join("plangraph/spawner")).unwrap();
    link(&source.join("plangraph"), &dir.join("plangraph"));
    link(
        &source.join("plangraph/spawner"),
        &dir.join("plangraph/spawner"),
    );
}

/// The default launch adapter is asked through the launch module's own import.
#[test]
fn spawnd_ready_refuses_an_installation_without_the_launch_module() {
    let python = test_python::command();
    let source = python
        .get_envs()
        .find_map(|(key, value)| (key == "PYTHONPATH").then_some(value).flatten())
        .map(PathBuf::from)
        .unwrap();
    let tmp = TempDir::new();
    let home = tmp.path();
    let tools = home.join("tools");
    std::fs::create_dir(&tools).unwrap();
    write_script(&tools, "adapter", "#!/bin/sh\nexit 0\n");
    let package = home.join("src");
    installation(&source, &package);
    let mut command = daemon(home, home, "codex");
    command
        .env_remove("PG_SPAWND_LAUNCH_CMD")
        .env("PG_SPAWND_PYTHON", python.get_program())
        .env("PYTHONPATH", &package)
        .env("PYTHONDONTWRITEBYTECODE", "1");
    let daemon = serve(command, home);

    // Other checks fail on this bare host; only the adapter is under test.
    let complete = ready_with(home, &daemon.socket, &["--receipt"]);
    assert_eq!(answer(&complete, 0)["checks"]["adapter"], "ok");
    std::fs::remove_file(package.join("plangraph/spawner/launch_spec.py")).unwrap();
    let partial = ready_with(home, &daemon.socket, &["--receipt"]);
    assert_eq!(answer(&partial, 0)["checks"]["adapter"], "failed");
}

/// Neither adapter probe leaves bytecode in a checkout it could write to.
#[test]
fn spawnd_ready_leaves_no_bytecode_in_the_checkout() {
    let python = test_python::command();
    let source = python
        .get_envs()
        .find_map(|(key, value)| (key == "PYTHONPATH").then_some(value).flatten())
        .map(PathBuf::from)
        .unwrap();
    let tmp = TempDir::new();
    let home = tmp.path();
    std::fs::create_dir(home.join("tools")).unwrap();
    let checkout = home.join("src");
    let mut caches = Vec::new();
    let mut folders = vec![source.join("plangraph")];
    while let Some(folder) = folders.pop() {
        let into = checkout.join(folder.strip_prefix(&source).unwrap());
        std::fs::create_dir_all(&into).unwrap();
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.ends_with("__pycache__") {
                continue;
            }
            if path.is_dir() {
                folders.push(path);
            } else {
                let file = into.join(path.file_name().unwrap());
                std::fs::write(file, std::fs::read(path).unwrap()).unwrap();
            }
        }
        caches.push(into.join("__pycache__"));
    }
    let mut command = daemon(home, home, "codex");
    command
        .env_remove("PG_SPAWND_ADAPTER")
        .env_remove("PG_SPAWND_LAUNCH_CMD")
        .env("PG_SPAWND_PYTHON", python.get_program())
        .env("PYTHONPATH", &checkout);
    let daemon = serve(command, home);
    // Whatever the daemon's own start imported is not this check's doing.
    for cache in &caches {
        let _ = std::fs::remove_dir_all(cache);
    }
    let checked = ready_with(home, &daemon.socket, &["--receipt"]);
    assert_eq!(answer(&checked, 0)["checks"]["adapter"], "ok");
    let written: Vec<_> = caches.iter().filter(|cache| cache.exists()).collect();
    assert!(written.is_empty(), "{written:?}");
}
