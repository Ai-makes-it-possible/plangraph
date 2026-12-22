use super::{external_run, tests::launch_git};
use serde_json::{json, Value};
use std::path::Path;

#[test]
fn writer_brief_checks_host_lanes_and_requires_an_explicit_keeper_lane_override() {
    let fixture = tempfile::tempdir().unwrap();
    let cwd = fixture.path();
    launch_git(cwd, &["init", "-q"]);
    launch_git(cwd, &["commit", "--allow-empty", "-qm", "fixture"]);
    let (header, body) = include_str!("../../tests/fixtures/batch-writer-input.txt")
        .split_once('\n')
        .unwrap();
    let mut input: Value = serde_json::from_str(body).unwrap();
    input["run"]["base"] = json!("HEAD");
    let prompt = cwd.join("prompt");
    let state = cwd.join("state");
    let holder = state.join("runs/run-holder");
    std::fs::create_dir_all(&holder).unwrap();
    let record_path = holder.join("record.json");
    let live_writer = r#"{"status":"running","role":"implement","item_key":"demo:FIXTURE","fleet_session_name":"writer-fixture"}"#;
    std::fs::write(&record_path, live_writer).unwrap();
    let check = |repo: &Path, keys: &[String], reason: Option<&str>| {
        crate::lane_launch::check_writer_lanes(&state, Some(repo), keys, reason, |_, _, reason| {
            if reason == Some("approved parallel repair") {
                return Ok(true);
            }
            Err(crate::lane_guard::Refusal {
                code: "lane_collision",
                message: "lane_collision: demo:FIXTURE is held by live lane lane/keeper".into(),
            })
        })
        .map(|_| ())
        .map_err(|error| std::io::Error::other(error.message))
    };
    let fresh = |input: &Value| {
        std::fs::write(&prompt, format!("{header}\n{input}")).unwrap();
        external_run::fresh_prompt_with(&prompt, cwd, check)
    };
    let error = fresh(&input).unwrap_err().to_string();
    assert!(error.contains("demo:FIXTURE is held by live lane writer-fixture"));
    std::fs::remove_file(&record_path).unwrap();
    let error = fresh(&input).unwrap_err().to_string();
    assert!(error.contains("demo:FIXTURE is held by live lane lane/keeper"));
    input["lane_override"] = json!("  ");
    let error = fresh(&input).unwrap_err().to_string();
    assert!(error.contains("requires a nonblank single-line reason"));
    input["lane_override"] = json!("approved parallel repair");
    let (_, fields) = fresh(&input).unwrap();
    assert_eq!(fields["lane_override"], "approved parallel repair");
    external_run::recheck_with(cwd, &fields, check).unwrap();
    std::fs::write(&record_path, live_writer).unwrap();
    let error = external_run::recheck_with(cwd, &fields, check)
        .unwrap_err()
        .to_string();
    assert!(error.contains("demo:FIXTURE is held by live lane writer-fixture"));
}

/// The prompt of the child process that launches through the production entry.
const SPEC_PROMPT: &str = "PG_TEST_EXTERNAL_SPEC_PROMPT";

#[test]
fn external_first_launch_cannot_bypass_spec_policy() {
    if let Some(prompt) = std::env::var_os(SPEC_PROMPT).map(std::path::PathBuf::from) {
        match external_run::fresh_prompt(&prompt, prompt.parent().unwrap()) {
            Ok(_) => println!("spec-admitted"),
            Err(error) => println!("spec-refused {error}"),
        }
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    let cwd = fixture.path();
    launch_git(cwd, &["init", "-q"]);
    launch_git(cwd, &["commit", "--allow-empty", "-qm", "fixture"]);
    let (header, body) = include_str!("../../tests/fixtures/batch-writer-input.txt")
        .split_once('\n')
        .unwrap();
    let mut input: Value = serde_json::from_str(body).unwrap();
    input["run"]["base"] = json!("HEAD");
    input["lane_override"] = json!("a lane override never admits a missing spec");
    let prompt = cwd.join("prompt");
    std::fs::write(&prompt, format!("{header}\n{input}")).unwrap();
    let token = cwd.join("token");
    std::fs::write(&token, "fixture-token").unwrap();
    pg_worker_core::executable_test_support::write_ready_script(
        cwd,
        "curl",
        "#!/bin/sh\nIFS= read -r header\nprintf '%s' \"$FIXTURE_REPLY\"\n",
    );
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(
        std::iter::once(cwd.to_owned()).chain(std::env::split_paths(&inherited)),
    )
    .unwrap();
    let (_, module) = module_path!().split_once("::").unwrap();
    let start = |admit: bool| {
        let reply = json!({"work_exists":{"lanes":[]},"spec_gate":{"mode":"enforce",
            "admit":admit,"code":"spec_stale","detail":"changed: src/a.rs"}});
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("{module}::external_first_launch_cannot_bypass_spec_policy"),
                "--nocapture",
            ])
            .env(SPEC_PROMPT, &prompt)
            .env("PG_URL", "http://127.0.0.1")
            .env("PG_TOKEN_FILE", &token)
            .env("PLANGRAPH_SPAWN_STATE", cwd.join("state"))
            .env("PATH", &path)
            .env("FIXTURE_REPLY", reply.to_string())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let refused = start(false);
    assert!(
        refused
            .lines()
            .any(|line| line.contains("spec-refused spec_stale: ")
                && line.ends_with("changed: src/a.rs")),
        "{refused}"
    );
    let admitted = start(true);
    assert!(admitted.contains("spec-admitted"), "{admitted}");
}
