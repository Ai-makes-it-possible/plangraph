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
