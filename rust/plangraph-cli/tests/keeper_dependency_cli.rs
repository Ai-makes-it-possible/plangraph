#![cfg(unix)]

use pg_worker_core::executable_test_support::write_executable;
use serde_json::{json, Value};
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

/// The profile CLI sends one operation and refuses invalid decisions before transport.
#[test]
fn both_verbs_send_exactly_one_operation() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let credential = root.join("fixture.token");
    fs::write(&credential, "fixture").unwrap();
    fs::set_permissions(&credential, fs::Permissions::from_mode(0o600)).unwrap();
    let config = root.join("site.toml");
    fs::write(&config, "[keeper]\nurl = 'http://keeper.invalid'\n[keeper.profiles.router]\ntoken_file = '~/fixture.token'\n").unwrap();
    write_executable(root.join("curl"), "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$FIXTURE_ARGS\"\nprintf '%s\\n200\\napplication/json\\n13' '{\"applied\":1}'\n");
    let capture = root.join("request");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["keeper", "--as", "router"])
            .args(args)
            .env_clear()
            .env("HOME", root)
            .env("PATH", root)
            .env("PLANGRAPH_SITE_CONFIG", &config)
            .env("FIXTURE_ARGS", &capture)
            .output()
            .unwrap()
    };
    for (verb, op) in [("add-dep", "add_dep"), ("remove-dep", "remove_dep")] {
        for flags in [["--decision", "D-123"], ["--decision=D-123", "--json"]] {
            let output = run(&[verb, "demo:A", "demo:B", flags[0], flags[1]]);
            assert!(output.status.success(), "{verb}: {output:?}");
            let request = fs::read_to_string(&capture).unwrap();
            assert!(request.lines().any(|arg| arg.ends_with("/v1/apply_ops")));
            let body: Value = serde_json::from_str(request.lines().last().unwrap()).unwrap();
            assert_eq!(
                body,
                json!({"batch_ref":"D-123","ops":[{"op":op,"key":"demo:A","dep":"demo:B"}]})
            );
            fs::remove_file(&capture).unwrap();
        }
        for args in [
            vec![verb, "demo:A", "demo:B"],
            vec![verb, "demo:A", "demo:B", "--decision", "docs/D-123"],
        ] {
            let output = run(&args);
            assert_eq!(output.status.code(), Some(2), "{output:?}");
            assert!(!capture.exists());
        }
    }
}
