//! The `uv-guard` verb as the installed `plangraph-spawn` launcher reaches it.
use std::process::Command;

/// The launcher marks its forwarded call; the verb must still reach the guard. An empty search
/// path makes the guard's own report of the missing `uv` the proof that it ran.
#[test]
fn uv_guard_runs_behind_the_installed_launcher() {
    let empty = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .args(["uv-guard", "--version"])
        .current_dir(empty.path())
        .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
        .env("PG_SPAWND_PYTHON", empty.path().join("no-python"))
        .env_remove("PG_SPAWND_ADAPTER")
        .env("PATH", empty.path())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.starts_with("uv-guard: "), "{stderr}");
    assert_eq!(output.status.code(), Some(2), "{stderr}");
}
