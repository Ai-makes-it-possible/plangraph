use super::*;

fn program(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    pg_worker_core::executable_test_support::write_private_executable(path, "#!/bin/sh\n");
}

fn registry(home: &Path, root: &Path) {
    let config = home.join(".config/plangraph");
    std::fs::create_dir_all(&config).unwrap();
    let host = serde_json::json!({
        "id":"alpha-box","aliases":[],"class":"workstation","transport":"local","os":"linux",
        "repos":{"plangraph":{"root":root,"worktrees_root":home.join("lanes"),"remote":"origin",
                              "import_roots":[],"cache_env":{}}},
        "roles":["implement"],"state_dir":"/srv/state",
        "caps":{"max_runs":1,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":0},
        "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":1});
    let registry = serde_json::json!({"version":1,"self":"alpha-box","hosts":[host]});
    std::fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
}

fn site(home: &Path, text: &str) {
    let config = home.join(".config/plangraph");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("site.toml"), text).unwrap();
}

#[test]
fn the_client_is_found_in_the_default_checkout() {
    let home = tempfile::tempdir().unwrap();
    let env = BTreeMap::new();
    let checkout = home.path().join("code/plangraph").join(CLIENT);
    assert_eq!(
        path(home.path(), &env).unwrap(),
        checkout,
        "named while it is missing"
    );
    assert_eq!(missing(&checkout), Some("is missing"));
    std::fs::create_dir_all(checkout.parent().unwrap()).unwrap();
    std::fs::write(&checkout, "text").unwrap();
    assert_eq!(missing(&checkout), Some("is not executable"));
    program(&checkout);
    assert_eq!(missing(&checkout), None);
    site(home.path(), "[paths]\ncheckout = \"~/elsewhere\"\n");
    let moved = home.path().join("elsewhere").join(CLIENT);
    assert_eq!(path(home.path(), &env).unwrap(), moved);
}

#[test]
fn the_registered_checkout_and_then_a_setting_name_the_client() {
    let home = tempfile::tempdir().unwrap();
    let env = BTreeMap::new();
    let root = home.path().join("registered");
    registry(home.path(), &root);
    let checkout = home.path().join("code/plangraph").join(CLIENT);
    assert_eq!(path(home.path(), &env).unwrap(), root.join(CLIENT));
    program(&checkout);
    assert_eq!(
        path(home.path(), &env).unwrap(),
        checkout,
        "a registered one that is absent"
    );
    program(&root.join(CLIENT));
    assert_eq!(path(home.path(), &env).unwrap(), root.join(CLIENT));
    site(home.path(), "[paths]\nfleet_msg = \"~/own/fleet-msg\"\n");
    assert_eq!(
        path(home.path(), &env).unwrap(),
        home.path().join("own/fleet-msg")
    );
}

#[test]
fn a_site_config_that_cannot_be_read_is_an_error_not_the_default_client() {
    let home = tempfile::tempdir().unwrap();
    program(&home.path().join("code/plangraph").join(CLIENT));
    site(home.path(), "[paths\n");
    let error = path(home.path(), &BTreeMap::new()).unwrap_err();
    assert!(error.contains("site config invalid"), "{error}");
    assert!(error.contains("site.toml"), "{error}");
    let said = status(home.path()).unwrap();
    assert!(said.contains(&error), "{said}");
}

/// A live session inherits its role's service route without editing the original inventory.
#[test]
fn live_inventory_uses_the_role_route_and_preserves_relative_key_references() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("inventory.json");
    let data = serde_json::json!({
        "hosts": [{"host":"fixture","key_file":"key.fixture"}],
        "agents":{"lead":"fixture"}
    });
    std::fs::write(&file, data.to_string()).unwrap();
    let projected = live_inventory(&file, "lead", "lead-0042").unwrap().unwrap();
    let view: Value =
        serde_json::from_reader(std::fs::File::open(projected.path()).unwrap()).unwrap();
    assert_eq!(view["agents"]["lead-0042"], "fixture");
    assert_eq!(
        view["hosts"][0]["key_file"],
        dir.path().join("key.fixture").to_str().unwrap()
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), data.to_string());
}

/// A known session routed to a different host cannot shadow the configured role.
#[test]
fn a_conflicting_session_alias_is_refused() {
    let inventory = tempfile::NamedTempFile::new().unwrap();
    let data = serde_json::json!({"agents": {"overseer": "one", "session": "two"}});
    std::fs::write(inventory.path(), data.to_string()).unwrap();
    assert_eq!(
        live_inventory(inventory.path(), "overseer", "session").unwrap_err(),
        "live session conflicts with the configured fleet bus route",
    );
}

/// Release capture and live publication can use a launcher installed by setup.
#[cfg(unix)]
#[test]
fn setup_launcher_can_be_snapshotted_and_replaced_by_release() {
    use std::io::Write;
    let home = tempfile::tempdir().unwrap();
    program(&home.path().join("code/plangraph").join(CLIENT));
    setup_apply(home.path()).unwrap();
    let launcher = installed(home.path());
    crate::atomic::regular(&launcher).unwrap();
    crate::atomic::publish_executable_with(&launcher, |file| file.write_all(b"release fixture"))
        .unwrap();
    assert_eq!(std::fs::read(launcher).unwrap(), b"release fixture");
}
