#![cfg(unix)]

use pg_worker_core::executable_test_support::write_private_executable;
use std::{env, fs, process::Command};

/// A usable repository pin does not hide a broken stable Cargo component.
#[test]
fn readiness_reports_unusable_stable_cargo_with_rustup_repair() {
    let fixture = tempfile::tempdir().unwrap();
    let project = fixture.path();
    fs::write(
        project.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.2.3\"\n",
    )
    .unwrap();
    write_private_executable(
        &project.join("cargo"),
        r#"#!/bin/sh
case "$*" in
    "$REJECT_CARGO --version") exit 1 ;;
    '+1.2.3 --version'|'+stable --version') exit 0 ;;
esac
exit 2
"#,
    );
    let path = env::join_paths(
        std::iter::once(project.to_owned()).chain(env::split_paths(&env::var_os("PATH").unwrap())),
    )
    .unwrap();
    for (reject, expected) in [
        ("+stable", Some("cargo +stable --version failed; run rustup toolchain uninstall stable && rustup toolchain install stable --profile minimal")),
        ("+1.2.3", Some("cargo +1.2.3 --version failed; install the checkout's pinned toolchain")),
        ("", None),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_pg-host-readiness"))
            .args(["--json", "--project"])
            .arg(project)
            .arg("--codex")
            .arg(project.join("fixture-no-codex"))
            .env("CODEX_HOME", project)
            .env("PATH", &path)
            .env("REJECT_CARGO", reject)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let findings: Vec<_> = report["errors"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|error| error.as_str()?.strip_prefix("toolchain: "))
            .collect();
        assert_eq!(findings, expected.into_iter().collect::<Vec<_>>(), "{report}");
    }
}
