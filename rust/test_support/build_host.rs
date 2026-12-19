//! Configure host discovery and Cargo placement for a fixture subprocess.

use std::{fs, path::Path, process::Command};

pub fn configure(command: &mut Command, root: &Path, host: &str, mount: Option<&Path>) {
    fs::create_dir_all(root).unwrap();
    let root = root.canonicalize().unwrap();
    let config = root.join("config");
    let registry = config.join("plangraph");
    let profiles = root.join("configuration/hosts");
    fs::create_dir_all(&registry).unwrap();
    fs::create_dir_all(&profiles).unwrap();
    fs::write(
        registry.join("hosts.json"),
        serde_json::json!({
            "self": host,
            "hosts": [{"id": host, "roles": ["implement"], "repos": {"plangraph": {"root": root}}}],
        })
        .to_string(),
    )
    .unwrap();
    let mut profile = format!("host = {host:?}\n");
    command
        .env("XDG_CONFIG_HOME", config)
        .env("XDG_STATE_HOME", root.join("state"))
        .env("PLANGRAPH_HOST_NAME", host)
        .env_remove("PLANGRAPH_WORKTREE_MOUNTS")
        .env_remove("PLANGRAPH_DISK_MIN_FREE_PERCENT")
        .env_remove("PLANGRAPH_ADMITTED_CARGO_TARGET")
        .env_remove("PLANGRAPH_CARGO_TARGET_DIR");
    if let Some(mount) = mount {
        fs::create_dir_all(mount).unwrap();
        let mount = mount.canonicalize().unwrap();
        let path = serde_json::to_string(&mount).unwrap();
        profile.push_str(&format!(
            "[[drives]]\npath = {path}\nroles = ['build']\norder = 1\n"
        ));
        command
            .env("PLANGRAPH_BUILD_MOUNTS", &mount)
            .env("PG_TEST_BUILD_MOUNT", &mount);
    } else {
        command
            .env_remove("PLANGRAPH_BUILD_MOUNTS")
            .env_remove("PG_TEST_BUILD_MOUNT");
    }
    fs::write(profiles.join(format!("{host}.toml")), profile).unwrap();
}
