use super::*;
use serde_json::json;

/// The host install includes each deployable binary, even without a Cargo metadata mark.
#[test]
fn release_plan_covers_manifest_binaries_for_the_host() {
    const FIXTURE_HOME: &str = "PG_TEST_RELEASE_PLAN_HOME";
    let Some(home) = std::env::var_os(FIXTURE_HOME) else {
        let fixture = tempfile::tempdir().unwrap();
        let module = module_path!().split_once("::").unwrap().1;
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("{module}::release_plan_covers_manifest_binaries_for_the_host"),
                "--nocapture",
            ])
            .env(FIXTURE_HOME, fixture.path().join("home"))
            .env("XDG_CONFIG_HOME", fixture.path().join("config"))
            .env_remove("PG_HOST_ROLES")
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "{result:?}"
        );
        return;
    };
    let home = Path::new(&home);
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let release = ReleaseStamp::from_repo(&repo).unwrap();
    let manifest = crate::deploy_manifest::Manifest::load_from_repo(&repo).unwrap();
    let metadata = plan::workspace_metadata(&repo, Path::new("cargo")).unwrap();
    let config = pg_worker_core::host_profile::HostProfile::config_directory(home);
    fs::create_dir_all(&config).unwrap();
    for role in ["worker", "wsl", "keeper"] {
        let roles = [role.to_owned()].into_iter().collect();
        fs::write(config.join("host-roles"), role).unwrap();
        let deployed = binaries::deployed(&repo, &release, home, role == "keeper").unwrap();
        let expected: Vec<_> = manifest
            .binaries_for(&roles)
            .into_iter()
            .map(|(package, bin)| (package.into(), bin.into()))
            .collect();
        assert_eq!(deployed, expected, "{role}");
        let (binaries, _) = prepare(&metadata, role == "keeper", plan::plan, &deployed).unwrap();
        for (package, bin) in manifest.binaries_for(&roles) {
            assert!(
                binaries.contains(&(package.into(), bin.into())),
                "{role}: {package}/{bin}"
            );
        }
    }
}

fn metadata() -> serde_json::Value {
    let package = |name: &str, mark: &[&str]| {
        json!({"name": name, "targets": [{"name": name, "kind": ["bin"]}],
            "metadata": {"plangraph": {"host-binaries": mark}}})
    };
    json!({"packages": [package("pg-a", &["pg-a"]), package("pg-telemetry", &["pg-telemetry"])]})
}

#[test]
fn the_installer_refuses_a_plan_that_leaves_a_marked_binary_out() {
    let (binaries, args) = prepare(&metadata(), false, plan::plan, &[]).unwrap();
    assert_eq!(binaries.len(), 2);
    assert!(args.windows(2).any(|w| w == ["--bin", "pg-telemetry"]));
    // A generator that drops the new crate is caught by the marks, not by itself.
    let forgetful: Planner = |metadata, keeper| {
        let mut all = plan::plan(metadata, keeper)?;
        all.retain(|(_, name)| name != "pg-telemetry");
        Ok(all)
    };
    let error = prepare(&metadata(), false, forgetful, &[]).unwrap_err();
    assert!(error.contains("pg-telemetry"), "{error}");
}

#[test]
fn the_installer_refuses_a_mark_of_the_wrong_type_before_it_builds() {
    let mut bad = metadata();
    bad["packages"][1]["metadata"]["plangraph"]["host-binaries"] = json!("pg-telemetry");
    let error = prepare(&bad, false, plan::plan, &[]).unwrap_err();
    assert!(error.contains("host-binaries must be a list"), "{error}");
}

#[test]
fn fleet_artifact_receipt_does_not_probe_process_inventory() {
    let result = reader_readback(false, |live| {
        assert!(!live, "fleet receipt must not scan /proc");
        Ok(Some(true))
    })
    .unwrap();
    assert_eq!(result, (None, Some(true)));
    let result = reader_readback(true, |live| Ok(Some(live))).unwrap();
    assert_eq!(result, (Some(true), None));
    let unavailable = |_| Err(io::Error::other("capability readback unavailable"));
    assert_eq!(reader_readback(false, unavailable).unwrap(), (None, None));
    assert!(reader_readback(true, unavailable).is_err());
}
