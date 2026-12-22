//! `pg-spawnd ready` answers from the serving daemon's own environment.
#![cfg(unix)]
#[path = "common/binary.rs"]
mod binary;
mod common;

use common::{wait_connect, ChildGuard, TempDir};
use pg_worker_core::executable_test_support::write_script;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

#[test]
fn spawnd_ready_checks_actual_launch_environment() {
    let tmp = TempDir::new();
    let tools = tmp.path().join("tools");
    std::fs::create_dir(&tools).unwrap();
    let harnesses = ["claude", "codex", "agy", "opencode"];
    for name in harnesses {
        write_script(&tools, name, "#!/bin/sh\nexit 0\n");
    }
    let adapter = write_script(&tools, "adapter", "#!/bin/sh\n[ \"$1\" = --help ]\n");
    let socket = tmp.path().join("spawnd.sock");
    let ready = |socket: &std::path::Path| -> Output {
        Command::new(binary::spawnd())
            .args(["ready", "--socket"])
            .arg(socket)
            .env_clear()
            .env("HOME", tmp.path())
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };

    let absent = ready(&socket);
    assert_eq!(absent.status.code(), Some(2), "{absent:?}");

    let mut serve = Command::new(binary::spawnd());
    serve
        .args(["serve", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(tmp.path().join("state"))
        .env_clear()
        .env("HOME", tmp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("PG_SPAWND_ADAPTER", &adapter)
        .env("OMNIROUTE_BASE_URL", "http://127.0.0.1:9/v1")
        .env("PLANGRAPH_GATEWAY_LOG_TOKEN", "fixture-credential")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for name in harnesses {
        serve.env(
            format!("PLANGRAPH_{}_BIN", name.to_uppercase()),
            tools.join(name),
        );
    }
    let _serve = ChildGuard {
        child: serve.spawn().unwrap(),
    };
    drop(wait_connect(&socket, Duration::from_secs(10)));

    let answer = |output: &Output| -> serde_json::Value {
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"))
    };
    let good = ready(&socket);
    assert_eq!(good.status.code(), Some(0), "{good:?}");
    let reply = answer(&good);
    assert_eq!(reply["status"], "ready");
    assert_eq!(
        reply["version"],
        concat!("pg-spawnd ", env!("CARGO_PKG_VERSION"))
    );
    for check in [
        "binary", "state", "adapter", "claude", "codex", "agy", "opencode", "gateway",
    ] {
        assert_eq!(reply["checks"][check], "ok", "{check}: {reply}");
    }

    std::fs::remove_file(tools.join("codex")).unwrap();
    write_script(&tools, "adapter", "#!/bin/sh\nexit 1\n");
    let bad = ready(&socket);
    assert_eq!(bad.status.code(), Some(1), "{bad:?}");
    let reply = answer(&bad);
    assert_eq!(reply["status"], "unready");
    assert_eq!(reply["checks"]["codex"], "missing");
    assert_eq!(reply["checks"]["adapter"], "failed");
    let said = format!("{reply}{}", String::from_utf8_lossy(&bad.stderr));
    assert!(said.contains("codex=missing"), "{said}");
    for private in ["fixture-credential", "127.0.0.1", tools.to_str().unwrap()] {
        assert!(!said.contains(private), "{said}");
    }
}
