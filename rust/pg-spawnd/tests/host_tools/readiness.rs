use std::process::Command;

/// A WSL hop can deliver guest diagnostics on stdout with CRLF line endings.
#[cfg(unix)]
#[test]
fn wsl_build_target_preserves_the_guest_disk_finding() {
    use pg_worker_core::executable_test_support::write_executable;
    let temp = tempfile::tempdir().unwrap();
    let script = "#!/bin/sh\n/bin/cat >/dev/null\nprintf 'guest notice\\r\\ndisk_low: fixture mount unavailable\\r\\n'\nexit 2\n";
    write_executable(temp.path().join("ssh"), script);
    let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .env("PATH", temp.path())
        .args(["host", "wsl-build-target", "fixture", "Fixture", "", ""])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(output.stderr, b"disk_low: fixture mount unavailable\n");
}

/// Host-specific drives belong in private site configuration and still reach the probe.
#[cfg(target_os = "linux")]
#[test]
fn build_target_reads_the_private_host_profile() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let config = home.join(".config/plangraph");
    std::fs::create_dir_all(config.join("hosts")).unwrap();
    std::fs::write(
        config.join("hosts.json"),
        serde_json::json!({
            "self": "fixture", "hosts": [{"id": "fixture", "repos": {"plangraph": {"root": home}}}]
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(config.join("hosts/fixture.toml"),
        "host = 'fixture'\n[[drives]]\npath = '/fixture-offline-build-drive'\nroles = ['build']\norder = 1\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .env_clear()
        .env("HOME", home)
        .args(["host", "build-target"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("/fixture-offline-build-drive"),
        "{output:?}"
    );
}

/// The service launch puts the configured Codex installation on PATH for all readiness probes.
#[cfg(unix)]
#[test]
fn readiness_sweep_uses_the_profiles_codex_bin() {
    use pg_worker_core::executable_test_support::write_executable;
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let config = home.join(".config/plangraph");
    let codex_bin = home.join(".nvm/versions/node/fixture/bin");
    let tools = home.join("tools");
    for dir in [&config.join("hosts"), &codex_bin, &tools] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(config.join("hosts.json"), r#"{"self":"fixture"}"#).unwrap();
    std::fs::write(
        config.join("hosts/fixture.toml"),
        "host = 'fixture'\ncodex_bin_dir = '$HOME/.nvm/versions/node/fixture/bin'\n",
    )
    .unwrap();
    write_executable(
        codex_bin.join("codex"),
        "#!/bin/sh\necho configured-codex\n",
    );
    write_executable(
        tools.join("python3"),
        "#!/bin/sh\n[ \"$*\" = '-m plangraph.spawner.host_ready' ] || exit 5\nexec codex\n",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .env_clear()
        .env("HOME", home)
        .env("PATH", tools)
        .current_dir(home)
        .args(["host", "readiness-sweep"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"configured-codex\n");
}
