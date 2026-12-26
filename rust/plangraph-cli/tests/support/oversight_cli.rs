use std::{path::Path, process::Command};

/// Run the installed binary with only the fixture's selected configuration.
pub(super) fn oversight_command(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("PLANGRAPH_ENV_FILE", home.join("empty.env"))
        .arg("oversight");
    command
}

pub(super) fn oversight(home: &Path, args: &[&str]) -> String {
    let output = oversight_command(home).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "oversight {args:?} exited {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Put an invented bus client where the default checkout of `home` holds it.
pub(super) fn bus_client(home: &Path, script: &str) {
    let tools = home.join("code/plangraph/tools");
    std::fs::create_dir_all(&tools).unwrap();
    let name = if cfg!(windows) {
        "fleet-msg.cmd"
    } else {
        "fleet-msg"
    };
    pg_worker_core::executable_test_support::write_executable(tools.join(name), script);
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        bin.join("fleet-name"),
        "#!/bin/sh\necho \"$1\"\n",
    );
}
