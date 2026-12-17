#![cfg(unix)]

#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

#[test]
fn fixround_profile_sync_repairs_permissions_even_when_bytes_match() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let spec = root.join("spec.json");
    fs::write(
        &spec,
        json!({
            "gateway_base_url":"http://127.0.0.1:1/v1",
            "tiers":[{"id":"fixture","gateway":"openrouter","model":"fixture/model",
                "max_input_tokens":16,"max_output_tokens":8}]
        })
        .to_string(),
    )
    .unwrap();
    let run = || {
        let output = test_python::command()
            .arg(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../tools/sync-openhands-profiles.py"),
            )
            .arg("--openhands-dir")
            .arg(root)
            .arg("--spec")
            .arg(&spec)
            .arg("--keys-file")
            .arg(root.join("absent-keys"))
            .arg("--litellm-env")
            .arg(root.join("absent-env"))
            .env("HOME", root)
            .env("USERPROFILE", root)
            .env("AUTOOS_HOST_NAME", "fixture")
            .env_remove("AUTOOS_OMNIROUTE_KEY")
            .env_remove("LITELLM_MASTER_KEY")
            .env_remove("AUTOOS_LITELLM_API_KEY")
            .env("OPENROUTER_API_KEY", "synthetic")
            .env(
                "PLANGRAPH_TEST_FLEET_SPAWND",
                env!("CARGO_BIN_EXE_pg-spawnd"),
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "profile sync failed: {}",
            output.status
        );
    };
    let dir = root.join("profiles");
    let path = dir.join("fixture.json");
    let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
    run();
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&path), 0o600);
    let original = fs::read(&path).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    run();
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&path), 0o600);
    assert!(fs::read(&path).unwrap() == original);
}
