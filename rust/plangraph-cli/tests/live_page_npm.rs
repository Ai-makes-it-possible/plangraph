//! What npm sees when the publisher builds the interface, through the real binary.

#![cfg(unix)]

#[path = "../../test_support/jail.rs"]
mod host;

use host::jail_starts;
use pg_worker_core::host_command::capture;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
    time::Duration,
};

const NPM: &str = r#"#!/bin/sh
env > "$npm_config_cache/npm-env"
test "$1" = run || exit 0
mkdir -p dist/assets
printf '<html><div id="root"></div><script src="./assets/a.js"></script></html>' > dist/index.html
echo 1 > dist/assets/a.js
"#;

/// A node installation with the stand-in npm, and a source to build.
fn lay_out(root: &Path) {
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
    pg_worker_core::executable_test_support::write_executable(
        root.join("node/bin/node"),
        "#!/bin/sh\nexit 0\n",
    );
    fs::write(root.join("state/render-tree/ui/package-lock.json"), "{}").unwrap();
}

/// The plan of a staged page that carries this word.
fn plan(word: &str) -> String {
    format!(r#"{{"items":[],"title":"{word}"}}"#)
}

/// Publish a page with `plan(word)`; `around` starts the publisher, when not empty.
fn publish(root: &Path, word: &str, around: &[&str]) -> Output {
    let page = format!(
        r#"<html><script type="application/json" id="snapshot-data">{}</script></html>"#,
        plan(word)
    );
    fs::write(root.join("staged.html"), page).unwrap();
    let publisher = env!("CARGO_BIN_EXE_plangraph");
    let mut command = match around {
        [] => Command::new(publisher),
        [program, args @ ..] => {
            let mut command = Command::new(program);
            command.args(args).arg(publisher);
            command
        }
    };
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
    result
}

/// Variables of the service, set in the publisher's own process, never reach npm or its settings.
#[test]
fn npm_gets_a_home_a_cache_and_no_settings_of_its_own_from_the_service() {
    if !jail_starts() {
        return;
    }
    let scratch = pg_page_check::Scratch::new().unwrap();
    let root = scratch.path();
    lay_out(root);
    publish(root, "one", &[]);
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

/// A leftover that stays, here because something is mounted in it, is reported and the fresh
/// data is published all the same.
#[test]
fn a_leftover_that_cannot_be_removed_does_not_stop_the_publication() {
    if !jail_starts() {
        return;
    }
    let scratch = pg_page_check::Scratch::new().unwrap();
    let root = scratch.path();
    lay_out(root);
    publish(root, "one", &[]);
    let held = root.join("state/web-builds/.tmp-stuck/held");
    fs::create_dir_all(&held).unwrap();
    let held = held.display().to_string();
    let around = [
        "/usr/bin/bwrap",
        "--die-with-parent",
        "--dev-bind",
        "/",
        "/",
    ];
    let result = publish(
        root,
        "two",
        &[&around[..], &["--tmpfs", &held, "--"]].concat(),
    );
    let said = String::from_utf8_lossy(&result.stderr);
    assert!(said.contains(".tmp-stuck"), "{said}");
    let served = fs::read_to_string(root.join("out/site/current/plan.json")).unwrap();
    assert_eq!(served, plan("two"));
}
