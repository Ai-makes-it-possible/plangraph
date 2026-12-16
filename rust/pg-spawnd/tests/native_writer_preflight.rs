//! Live check for a Windows Codex install. The default suite uses a policy fake.
#![cfg(windows)]

use std::{fs, process::Command};

#[test]
#[ignore = "requires a working Windows Codex workspace-write sandbox"]
fn windows_native_preflight_probes_git_and_cargo_writes() {
    let directory = tempfile::tempdir().unwrap();
    let checkout = directory.path().join("checkout");
    let target = directory.path().join("target");
    for path in [&checkout, &target] {
        fs::create_dir(path).unwrap();
    }
    assert!(pg_worker_core::git_test_support::command(&checkout)
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());
    let git = checkout.join(".git");
    let roots = pg_worker_core::host_readiness::writer_sandbox_args(&[git.clone(), target.clone()])
        .unwrap();
    let output = Command::new("codex")
        .current_dir(&checkout)
        .arg("sandbox")
        .args(roots)
        .args([
            "-c",
            "approval_policy=never",
            "--",
            env!("CARGO_BIN_EXE_pg-spawnd"),
            "--child-check-writes",
            "git",
        ])
        .arg(&git)
        .arg("git")
        .arg(git.join("objects"))
        .arg("cargo")
        .arg(&target)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
