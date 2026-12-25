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
        path(home.path(), &env),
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
    assert_eq!(path(home.path(), &env), moved);
}

#[test]
fn the_registered_checkout_and_then_a_setting_name_the_client() {
    let home = tempfile::tempdir().unwrap();
    let env = BTreeMap::new();
    let root = home.path().join("registered");
    registry(home.path(), &root);
    let checkout = home.path().join("code/plangraph").join(CLIENT);
    assert_eq!(path(home.path(), &env), root.join(CLIENT));
    program(&checkout);
    assert_eq!(
        path(home.path(), &env),
        checkout,
        "a registered one that is absent"
    );
    program(&root.join(CLIENT));
    assert_eq!(path(home.path(), &env), root.join(CLIENT));
    site(home.path(), "[paths]\nfleet_msg = \"~/own/fleet-msg\"\n");
    assert_eq!(path(home.path(), &env), home.path().join("own/fleet-msg"));
}
