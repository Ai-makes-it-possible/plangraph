use super::*;

/// Onboard from registry self, preserve legacy units, and keep the reader credential private.
#[test]
fn onboard_installs_and_verifies_the_timer_from_registry_self() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    let config = fixture.home.join(".config/plangraph");
    let units = fixture.home.join(".config/systemd/user");
    let deploy = fixture.repo.join("deploy/systemd");
    for directory in [&config, &units] {
        fs::create_dir_all(directory).unwrap();
    }
    let token = fixture.home.join("reader-input");
    fs::write(&token, "fixture secret value").unwrap();
    fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
    for unit in ["plangraph-host-sync.service", "plangraph-host-sync.timer"] {
        fs::write(deploy.join(unit), format!("tracked {unit}")).unwrap();
        fs::write(units.join(unit), format!("legacy {unit}")).unwrap();
    }
    Fixture::git_at(&fixture.repo, &["add", "deploy"]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "bootstrap units",
        ],
    );
    let local_bin = fixture.home.join(".local/bin");
    fs::create_dir_all(&local_bin).unwrap();
    write_executable(
        local_bin.join("plangraph"),
        "#!/bin/sh\nprintf '{\"name\":\"fixture-reader\",\"role\":\"reader\"}\\n'\n",
    );
    fs::write(config.join("hosts.json"), json!({
        "version": 1, "self": "fixture", "hosts": [{
            "id": "fixture", "aliases": [], "transport": "local", "os": "linux",
            "state_dir": fixture.home.join("runs"), "session_mb": 128,
            "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1, "mem_floor_mb": 1},
            "warmup": {"warmup_s": 1, "ramp_mb": {}}, "roles": ["implement"],
            "env": {"PG_URL": "http://127.0.0.1:9000", "PG_TOKEN_FILE": token,
                "PLANGRAPH_KEEPER_READER": "fixture-reader", "PLANGRAPH_GITHUB_REPO": "example/fixture",
                "PLANGRAPH_CARGO_TARGET_DIR": fixture.home.join("target")},
            "repos": {"plangraph": {"root": fixture.repo, "worktrees_root": fixture.home.join("worktrees"),
                "remote": "origin", "import_roots": [], "cache_env": {}}}
        }]
    }).to_string()).unwrap();
    write_executable(
        local_bin.join("plangraph-host-sync"),
        "#!/bin/sh\n# legacy\n",
    );
    fs::set_permissions(&token, fs::Permissions::from_mode(0o644)).unwrap();
    let refused = fixture.command(&["host-sync", "onboard"]);
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    assert!(String::from_utf8_lossy(&refused.stderr).contains("mode 0600"));
    assert!(!config.join("host-sync.json").exists());
    fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
    let result = fixture.command(&["host-sync", "onboard"]);
    assert!(result.status.success(), "{result:?}");
    assert!(!String::from_utf8_lossy(&result.stdout).contains("fixture secret value"));
    assert!(!String::from_utf8_lossy(&result.stderr).contains("fixture secret value"));
    assert_eq!(
        fs::metadata(&token).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let site = fs::read_to_string(config.join("site.toml")).unwrap();
    assert!(site.contains(token.to_str().unwrap()));
    assert!(!site.contains("fixture secret value"));
    let rollout: Value =
        serde_json::from_slice(&fs::read(config.join("host-sync.json")).unwrap()).unwrap();
    assert_eq!(rollout["host"], "fixture");
    assert_eq!(rollout["canary"], "fixture");
    assert!(rollout["spawn"]
        .as_array()
        .unwrap()
        .iter()
        .any(|arg| arg == "--dry-run"));
    assert!(config
        .join("host-sync-backup/plangraph-host-sync.timer")
        .is_file());
    assert!(config.join("host-sync-backup/legacy-host-sync").is_file());
    assert_eq!(
        fs::read_to_string(units.join("plangraph-host-sync.timer")).unwrap(),
        "tracked plangraph-host-sync.timer"
    );
}
