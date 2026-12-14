use std::{fs, process::Command};

/// Check and publish projections through the native command with no Python on PATH.
#[test]
fn genconfig_command_checks_and_writes_registry_projections() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("plangraph");
    fs::create_dir(&config).unwrap();
    let registry = config.join("hosts.json");
    fs::write(
        &registry,
        r#"{"hosts":[{"id":"local","transport":"local"},{"id":"a.b","transport":"ssh","os":"linux","repos":{"plangraph":{"root":"/srv/fixture"}}}]}"#,
    )
    .unwrap();

    let run = |operation| {
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env_clear()
            .env("XDG_CONFIG_HOME", root.path())
            .env("PATH", root.path())
            .args(["genconfig", operation])
            .output()
            .unwrap()
    };
    let rejected = run("check");
    assert_eq!(rejected.status.code(), Some(1));
    let diagnostic = String::from_utf8_lossy(&rejected.stderr);
    assert_eq!(diagnostic.lines().count(), 1);
    assert!(diagnostic.contains(r#"hosts[1].id: "a.b""#), "{diagnostic}");
    assert!(!config.join("ps-hosts.json").exists());

    fs::write(&registry, r#"{"hosts":[]}"#).unwrap();
    let drift = run("check");
    assert_eq!(drift.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&drift.stdout).contains("2 files differ"));
    assert!(!config.join("overflow-hosts.json").exists());
    assert!(run("write").status.success());
    let current = run("check");
    assert!(current.status.success(), "{current:?}");
    assert!(String::from_utf8_lossy(&current.stdout).contains("0 files differ"));
}
