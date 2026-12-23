//! A typed batch asks the Keeper's spec gate right before its new session starts, and a preview
//! asks nothing.
use super::sandbox::{Launcher, Sandbox};
#[path = "../../../test_support/spec_gate_keeper.rs"]
mod keeper;
use serde_json::{json, Value};
use std::fs;

pub fn check(launcher: &Launcher) {
    let s = Sandbox::new(launcher);
    let git = |args: &[&str]| {
        let out = pg_worker_core::git_test_support::command(&s.path("work"))
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "--allow-empty", "-qm", "fixture"]);
    let brief = include_str!("../fixtures/batch-writer-input.txt").replace(
        "1111111111111111111111111111111111111111",
        &git(&["rev-parse", "HEAD"]),
    );
    fs::write(s.path("prompt"), brief).unwrap();
    fs::write(s.path("token"), "fixture-token").unwrap();
    let (url, asked) = keeper::gate_keeper(true);
    let launch = |preview: &[&str]| {
        s.launch("writer")
            .env("PG_URL", &url)
            .env("PG_TOKEN_FILE", s.path("token"))
            .args(preview)
            .output()
            .unwrap()
    };

    let out = launch(&["--dry-run"]);
    assert_eq!(out.status.code(), Some(0), "{}", s.normalize(&out.stderr));
    assert!(asked.lock().unwrap().is_empty(), "a preview asked");

    let out = launch(&[]);
    let error = s.normalize(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{error}");
    assert!(
        error.contains(&keeper::REFUSAL.replace("BARE", "FIXTURE")),
        "{error}"
    );
    assert!(
        !s.path("child.json").exists(),
        "a refused writer was started"
    );
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 1, "{asked:?}");
    let asked: Value = serde_json::from_str(&asked[0]).unwrap();
    assert_eq!(asked, json!({"keys":["demo:FIXTURE"], "path":"fleet"}));
}
