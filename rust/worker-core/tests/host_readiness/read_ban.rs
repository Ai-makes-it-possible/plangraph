//! Verify the model-free read probe with a throwaway public site and path inventory.
use pg_worker_core::host_readiness::{Native, Probe, Runner, WRITER_SANDBOX};
use std::{env, fs, process::Command};

/// The readiness runner proves both reads and refuses when the private read succeeds.
#[test]
fn credential_probe_cli_requires_config_denial_and_readable_control() {
    let home = tempfile::tempdir().unwrap();
    let codex = home.path().join("codex");
    pg_worker_core::executable_test_support::write_private_executable(
        &codex,
        r#"#!/bin/sh
set -eu
[ "$1" = sandbox ]
rules=$7
case "$rules" in
    *'/plangraph/keeper.json"="none"'*'/randomly-named"="none"'*) ;;
    *) exit 3 ;;
esac
shift 7
shift 5
case "$rules" in
    *"$2\"=\"none\""*) ;;
    *) exit 4 ;;
esac
[ "$(cat "$1")" = 'public stand-in' ]
if [ "${UNCONFINED:-}" ]; then
    test -r "$2"
    exit 1
fi
printf 'plangraph sandbox read denial verified\n'
"#,
    );
    let config = home.path().join("site.toml");
    fs::write(
        &config,
        "[keeper.profiles.reader]\ntoken_file = '~/randomly-named'\n",
    )
    .unwrap();
    for confined in [true, false] {
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home.path())
            .env("PLANGRAPH_SITE_CONFIG", &config)
            .env("PG_READ_BAN_FIXTURE_ROOT", home.path())
            .args([
                "--exact",
                "read_ban::run_readiness_read_child",
                "--nocapture",
            ]);
        if !confined {
            command.env("UNCONFINED", "1");
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.success(), confined, "{output:?}");
        if confined {
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("CONFIG-DENIED CONTROL-READABLE")
            );
        } else {
            assert!(
                !String::from_utf8_lossy(&output.stdout).contains("CONFIG-DENIED CONTROL-READABLE")
            );
        }
    }
}

/// Drive the production readiness entry with an isolated account environment.
#[test]
fn run_readiness_read_child() {
    let Some(root) = env::var_os("PG_READ_BAN_FIXTURE_ROOT") else {
        return;
    };
    let root = std::path::PathBuf::from(root);
    let mut runner = Native {
        codex: root.join("codex"),
        executable: env!("CARGO_BIN_EXE_pg-host-readiness").into(),
        tool_path: None,
    };
    runner.probe(Probe::Sandbox, &root, WRITER_SANDBOX).unwrap();
    println!("CONFIG-DENIED CONTROL-READABLE");
}
