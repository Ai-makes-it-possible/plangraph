//! The shared nextest settings must load in both Cargo workspaces that hand them to nextest.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use std::path::Path;
use std::process::{Command, Output};

/// Run Cargo in `dir`.
fn cargo(dir: &Path, args: &[&str]) -> Output {
    let program = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    Command::new(program)
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

/// `cargo nextest list` with `config` and the profile `ci` in the workspace at `dir`. The binary list handed to
/// nextest is empty, so nothing is compiled; the file is still checked against the workspace's package graph.
fn list(dir: &Path, config: &str, scratch: &Path) -> (bool, String) {
    let metadata = cargo(
        dir,
        &[
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--filter-platform",
            "x86_64-unknown-linux-gnu",
        ],
    );
    let stderr = String::from_utf8_lossy(&metadata.stderr);
    assert!(metadata.status.success(), "{stderr}");
    let graph = scratch.join("metadata.json");
    std::fs::write(&graph, metadata.stdout).unwrap();
    let binaries = scratch.join("binaries.json");
    let none = format!(
        "{{\"rust-build-meta\":{{\"target-directory\":{:?},\"base-output-directories\":[],\
         \"non-test-binaries\":{{}},\"linked-paths\":[]}},\"rust-binaries\":{{}}}}",
        scratch.join("target")
    );
    std::fs::write(&binaries, none).unwrap();
    let out = cargo(
        dir,
        &[
            "nextest",
            "list",
            "--cargo-metadata",
            graph.to_str().unwrap(),
            "--binaries-metadata",
            binaries.to_str().unwrap(),
            "--config-file",
            config,
            "--profile",
            "ci",
        ],
    );
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    (out.status.success(), stderr)
}

#[test]
fn both_workspaces_accept_the_shared_nextest_settings() {
    let rust = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let scratch = tempfile::tempdir().unwrap();
    for (workspace, config) in [
        ("worker", "../.config/nextest.toml"),
        (".", ".config/nextest.toml"),
    ] {
        let (accepted, log) = list(&rust.join(workspace), config, scratch.path());
        assert!(accepted, "{workspace}: {log}");
    }
    // The check has teeth: a filter for a package the worker workspace lacks is refused.
    let refused = scratch.path().join("refused.toml");
    std::fs::write(
        &refused,
        "[[profile.ci.overrides]]\nfilter = \"package(plangraph-cli)\"\nretries = 1\n",
    )
    .unwrap();
    let config = refused.to_str().unwrap();
    let (accepted, log) = list(&rust.join("worker"), config, scratch.path());
    assert!(!accepted && log.contains("no packages matched"), "{log}");
}
