use std::process::Command;

/// The WSL step-plan route returns the structured probe failure before guest warnings.
#[cfg(unix)]
#[test]
fn wsl_step_plan_keeps_disk_finding_ahead_of_guest_warnings() {
    use pg_worker_core::executable_test_support::write_executable;
    use std::{io::Write, process::Stdio};
    let home = tempfile::tempdir().unwrap();
    let settings = home.path().join("guest.env");
    std::fs::write(&settings, "invalid guest line\n").unwrap();
    write_executable(home.path().join("pg-spawnd"), "#!/bin/sh\n[ \"$*\" = 'host build-target' ] || exit 3\necho 'disk_low: fixture drive unavailable' >&2\nexit 2\n");
    let mut child = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", home.path())
        .env("PLANGRAPH_ENV_FILE", settings)
        .arg("steps")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(
        child.stdin.take().unwrap(),
        "{}",
        serde_json::json!({"host_env_defaults": true,
        "steps": [{"argv": ["pg-spawnd", "host", "build-target"]}]})
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(output.stderr, b"disk_low: fixture drive unavailable\n");
}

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
