//! What npm sees when the publisher builds the interface, through the real binary.

use pg_worker_core::host_command::capture;
use std::{fs, process::Command, time::Duration};

const NPM: &str = r#"#!/bin/sh
env > "$npm_config_cache/npm-env"
test "$1" = run || exit 0
mkdir -p dist/assets
printf '<html><div id="root"></div><script src="./assets/a.js"></script></html>' > dist/index.html
echo 1 > dist/assets/a.js
"#;

/// Variables of the service, set in the publisher's own process, never reach npm or its settings.
#[cfg(unix)]
#[test]
fn npm_gets_a_home_a_cache_and_no_settings_of_its_own_from_the_service() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let root = scratch.path();
    for dir in [
        "out",
        "home",
        "node/bin",
        "node/lib/node_modules/npm/bin",
        "state/render-tree/ui",
    ] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let program = "node/lib/node_modules/npm/bin/npm-cli.js";
    pg_worker_core::executable_test_support::write_executable(root.join(program), NPM);
    std::os::unix::fs::symlink(root.join(program), root.join("node/bin/npm")).unwrap();
    fs::write(root.join("state/render-tree/ui/package-lock.json"), "{}").unwrap();
    fs::write(
        root.join("staged.html"),
        r#"<html><script type="application/json" id="snapshot-data">{"items":[]}</script></html>"#,
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .args(["live-page", "publish", "--page"])
        .arg(root.join("staged.html"))
        .env_clear()
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("node/bin").display()),
        )
        .env("HOME", root.join("home"))
        .env("PLANGRAPH_OUT", root.join("out"))
        .env("PLANGRAPH_LIVE_TREE", root.join("live"))
        .env("PLANGRAPH_STATE", root.join("state/ledger.json"))
        .env("PLANGRAPH_REPO", "owner/repo")
        .env("PLANGRAPH_GH_TOKEN_FILE", root.join("token"))
        .env("GH_TOKEN", "secret")
        .env("NPM_TOKEN", "secret")
        .env("npm_config_registry", "http://registry.invalid")
        .env("npm_config_userconfig", root.join("home/.npmrc"));
    let result = capture(&mut command, Duration::from_secs(30)).unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let seen = fs::read_to_string(root.join("state/npm-cache/npm-env")).unwrap();
    let value = |name: &str| {
        seen.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
    };
    for line in seen.lines() {
        let name = line.split_once('=').unwrap().0;
        assert!(
            [
                "PATH",
                "HOME",
                "PLANGRAPH_BUILD_SHA",
                "npm_config_cache",
                "npm_config_userconfig",
                "npm_config_globalconfig",
                "PWD",
                "SHLVL",
                "_",
                "OLDPWD"
            ]
            .contains(&name),
            "{name}"
        );
    }
    let state = root.join("state").display().to_string();
    for name in [
        "HOME",
        "npm_config_cache",
        "npm_config_userconfig",
        "npm_config_globalconfig",
    ] {
        let path = value(name).unwrap_or_default();
        assert!(path.starts_with(&state), "{name}={path}");
    }
    assert_ne!(
        value("npm_config_userconfig"),
        value("npm_config_globalconfig")
    );
}
