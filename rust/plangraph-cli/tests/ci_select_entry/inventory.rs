use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// Read the production inventory without starting platform-specific replay processes.
pub(super) fn read(root: &Path) -> Value {
    let tools = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools");
    let (_fixture, helper) = windows_helper();
    let output = super::test_python::command()
        .current_dir(&tools)
        .env("PLANGRAPH_CI_BIN", env!("CARGO_BIN_EXE_plangraph"))
        .env("PLANGRAPH_TEST_FLEET_SPAWND", helper)
        .args(["-c", "from merge_batch_plan import replay_inventory; from pathlib import Path; import json, sys; print(json.dumps(replay_inventory(Path(sys.argv[1]), 'HEAD^', 'HEAD')))"])
        .arg(root).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Build the fixture's Windows command provider as a native executable for the Python caller.
pub(super) fn windows_helper() -> (tempfile::TempDir, PathBuf) {
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("windows_commands.rs");
    let binary = fixture
        .path()
        .join(format!("windows_commands{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(
        &source,
        r##"
use std::io::Read;

fn main() {
    assert!(std::env::args().skip(1).eq(["windows-ci-commands"]));
    let mut workflow = String::new();
    std::io::stdin().read_to_string(&mut workflow).unwrap();
    assert!(workflow.lines().any(|line| line.trim() == "- run: cargo test -p demo"));
    println!("{}", r#"[["cargo", "test", "-p", "demo"]]"#);
}
"##,
    )
    .unwrap();
    let output = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    (fixture, binary)
}
