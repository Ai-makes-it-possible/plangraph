use super::*;

/// Call the real host-sync command with the test-only mount probe linked into this harness.
fn onboard(fixture: &Fixture, args: &[&str]) -> Output {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "onboard::fixture_onboard", "--nocapture"])
        .env_clear()
        .env("HOME", &fixture.home)
        .env("PATH", &fixture.tools)
        .env("PG_TEST_BUILD_MOUNT", fixture.home.join("build-mount"))
        .env("PG_TEST_ONBOARD_ARGS", json!(args).to_string())
        .current_dir(fixture.temp.path())
        .output()
        .unwrap()
}

/// Run onboarding in the isolated child with its own host and mount configuration.
#[test]
fn fixture_onboard() {
    if let Ok(args) = std::env::var("PG_TEST_ONBOARD_ARGS") {
        let args: Vec<String> = serde_json::from_str(&args).unwrap();
        let argv = std::iter::once("onboard".into())
            .chain(args.into_iter().map(std::ffi::OsString::from))
            .collect::<Vec<_>>();
        std::process::exit(plangraph_cli::host_sync::run_cli(&argv));
    }
}

/// Prepare a registry and host home with an available synthetic build drive.
fn setup() -> Fixture {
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
    let mount = fixture.home.join("build-mount");
    fs::create_dir(&mount).unwrap();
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
                "PLANGRAPH_BUILD_MOUNTS": mount,
                "PLANGRAPH_CARGO_TARGET_DIR": mount.join("plangraph/cargo-target")},
            "repos": {"plangraph": {"root": fixture.repo, "worktrees_root": fixture.home.join("worktrees"),
                "remote": "origin", "import_roots": [], "cache_env": {}}}
        }]
    }).to_string()).unwrap();
    write_executable(
        local_bin.join("plangraph-host-sync"),
        "#!/bin/sh\n# legacy\n",
    );
    fixture
}

/// Onboard from registry self, preserve legacy units, and keep the reader credential private.
#[test]
fn onboard_installs_and_verifies_the_timer_from_registry_self() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = setup();
    let config = fixture.home.join(".config/plangraph");
    let units = fixture.home.join(".config/systemd/user");
    let token = fixture.home.join("reader-input");
    fs::set_permissions(&token, fs::Permissions::from_mode(0o644)).unwrap();
    let refused = onboard(&fixture, &[]);
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    assert!(String::from_utf8_lossy(&refused.stderr).contains("mode 0600"));
    assert!(!config.join("host-sync.json").exists());
    fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
    let result = onboard(&fixture, &[]);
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

/// Use the same service PATH for empty, whitespace-only, and missing registry values.
#[test]
fn onboarding_uses_the_default_path_for_blank_registry_values() {
    let fixture = setup();
    let config = fixture.home.join(".config/plangraph");
    let registry_path = config.join("hosts.json");
    let mut registry: Value = serde_json::from_slice(&fs::read(&registry_path).unwrap()).unwrap();
    let onboard_path = || {
        let result = onboard(&fixture, &[]);
        assert!(result.status.success(), "{result:?}");
        fs::read_to_string(config.join("host-sync.env"))
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("PATH="))
            .unwrap()
            .to_owned()
    };
    let default = onboard_path();
    assert_ne!(default, "\"\"");
    let actual = ["", "   "].map(|path| {
        registry["hosts"][0]["env"]["PATH"] = json!(path);
        fs::write(&registry_path, registry.to_string()).unwrap();
        onboard_path()
    });
    assert_eq!(actual, [default.clone(), default]);

    registry["hosts"][0]["env"]["PATH"] = json!("/fixture/bin:/usr/bin");
    fs::write(&registry_path, registry.to_string()).unwrap();
    assert_eq!(onboard_path(), "\"/fixture/bin:/usr/bin\"");
}

/// A registry argument supplies the build drive and both generated Cargo variables.
#[test]
fn onboarding_resolves_the_selected_registry_and_refuses_target_drift() {
    let fixture = setup();
    let config = fixture.home.join(".config/plangraph");
    fs::create_dir(config.join("hosts")).unwrap();
    fs::write(
        config.join("hosts/fixture.toml"),
        format!(
            "host='fixture'\n[[drives]]\npath='{}'\nroles=['build']\norder=1\n",
            fixture.home.join("build-mount").display()
        ),
    )
    .unwrap();
    let mut registry: Value =
        serde_json::from_slice(&fs::read(config.join("hosts.json")).unwrap()).unwrap();
    let alternate = fixture.home.join("alternate.json");
    registry["hosts"][0]["transport"] = json!("ssh");
    registry["hosts"][0]["ssh_target"] = json!("fixture-hop");
    registry["hosts"][0]["wsl_distro"] = json!("Fixture");
    registry["hosts"][0]["env"]
        .as_object_mut()
        .unwrap()
        .remove("PLANGRAPH_CARGO_TARGET_DIR");
    fs::write(&alternate, registry.to_string()).unwrap();
    let mut default = registry.clone();
    default["self"] = json!("other-fixture");
    default["hosts"][0]["id"] = json!("other-fixture");
    default["hosts"][0]["env"]["PLANGRAPH_BUILD_MOUNTS"] = json!("/fixture-offline-build-mount");
    fs::write(config.join("hosts.json"), default.to_string()).unwrap();
    let run = || onboard(&fixture, &[alternate.to_str().unwrap()]);
    let result = run();
    assert!(result.status.success(), "{result:?}");
    let env = fs::read_to_string(config.join("host-sync.env")).unwrap();
    for key in ["CARGO_TARGET_DIR", "PLANGRAPH_CARGO_TARGET_DIR"] {
        assert!(
            env.lines().any(|line| line
                == format!(
                    "{key}=\"{}\"",
                    fixture
                        .home
                        .join("build-mount/plangraph/cargo-target")
                        .display()
                )),
            "{env}"
        );
    }
    registry["hosts"][0]["env"]["CARGO_TARGET_DIR"] = json!(fixture.home.join("outside"));
    fs::write(&alternate, registry.to_string()).unwrap();
    let refused = run();
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("cargo-target-mismatch: CARGO_TARGET_DIR"),
        "{refused:?}"
    );
    assert_eq!(
        fs::read_to_string(config.join("host-sync.env")).unwrap(),
        env
    );
}

/// A blank target assertion leaves both generated Cargo paths on the selected drive.
#[test]
fn onboarding_uses_the_selected_target_for_blank_registry_assertions() {
    let fixture = setup();
    let config = fixture.home.join(".config/plangraph");
    let registry_path = config.join("hosts.json");
    let mut registry: Value = serde_json::from_slice(&fs::read(&registry_path).unwrap()).unwrap();
    registry["hosts"][0]["env"]["CARGO_TARGET_DIR"] = json!("");
    registry["hosts"][0]["env"]["PLANGRAPH_CARGO_TARGET_DIR"] = json!("   ");
    fs::write(&registry_path, registry.to_string()).unwrap();
    let result = onboard(&fixture, &[]);
    assert!(result.status.success(), "{result:?}");
    let env = fs::read_to_string(config.join("host-sync.env")).unwrap();
    let target = fixture.home.join("build-mount/plangraph/cargo-target");
    for key in ["CARGO_TARGET_DIR", "PLANGRAPH_CARGO_TARGET_DIR"] {
        assert!(
            env.lines()
                .any(|line| line == format!("{key}=\"{}\"", target.display())),
            "{env}"
        );
    }
}

/// Expose release evidence under the registry id even if its good marker uses an alias.
#[test]
fn release_receipts_resolve_an_aliased_marker_key() {
    let fixture = setup();
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    let config = fixture.home.join(".config/plangraph");
    let registry_path = config.join("hosts.json");
    let mut registry: Value = serde_json::from_slice(&fs::read(&registry_path).unwrap()).unwrap();
    registry["hosts"][0]["aliases"] = json!(["fixture-alias"]);
    // Keep this rollout's fake Cargo target and exclude build mounts from readback.
    registry["hosts"][0]["roles"] = json!([]);
    registry["hosts"][0]["env"]
        .as_object_mut()
        .unwrap()
        .remove("PLANGRAPH_BUILD_MOUNTS");
    fs::write(&registry_path, registry.to_string()).unwrap();
    fs::remove_dir(fixture.home.join("build-mount")).unwrap();
    // The fixture registry is written after install so it does not trigger projection generation.
    fs::remove_file(&registry_path).unwrap();
    fixture.configure("fixture-alias", "fixture-alias");
    fixture.checks(Some("success"));
    let installed = fixture.run();
    assert!(installed.status.success(), "{installed:?}");
    fs::write(&registry_path, registry.to_string()).unwrap();
    fs::write(
        config.join("host-sync.json"),
        fs::read(&fixture.config).unwrap(),
    )
    .unwrap();
    let result = fixture.command(&[
        "host-sync",
        "--release-receipts",
        registry_path.to_str().unwrap(),
    ]);
    assert!(result.status.success(), "{result:?}");
    let rows: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(rows["fixture"]["revision"], fixture.tip, "{rows}");
    assert_eq!(rows["fixture"]["rollout_host"], "fixture-alias", "{rows}");
}
