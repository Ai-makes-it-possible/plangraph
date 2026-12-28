#[path = "../../test_support/writer_proc.rs"]
mod writer_proc;
use super::super::claim_watch::maintain;
use super::*;
use crate::test_python::cargo_manifest;
use pg_worker_core::{
    executable_test_support::write_private_executable, git_test_support, run::record::run_dir,
};
use std::{fs, process::Command};

const FIXTURE: &str = "PG_LAUNCH_CLAIM_FIXTURE";
const ORIGIN: &str = "https://github.com/example/repo.git";
const RUN: &str = "run-first";
const PROMPT: &str = "Fixture\n\nPlan item: demo:ONE";
const LEASE: &str = "2099-01-01T00:00:00Z";

/// Isolate the Keeper and its login from concurrent tests.
fn fixture(test: &str) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(FIXTURE) {
        return Some(path.into());
    }
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    fs::write(path.join("token"), "fixture-token").unwrap();
    write_private_executable(
        path.join("curl"),
        r#"#!/bin/sh
for arg do target=$arg; done
case "$target" in
    */snapshot) cat "$PG_LAUNCH_CLAIM_FIXTURE/snapshot";;
    */show)
        printf '%s\n' show >> "$PG_LAUNCH_CLAIM_FIXTURE/calls"
        cat "$PG_LAUNCH_CLAIM_FIXTURE/item";;
    *) exit 99;;
esac
"#,
    );
    write_private_executable(
        path.join("pg"),
        r#"#!/bin/sh
cd "$PG_LAUNCH_CLAIM_FIXTURE" || exit 99
printf '%s\n' "$1" >> calls
case "$1" in
    whoami) printf '%s' '{"name":"fixture-holder"}';;
    show) cat item;;
    claim-batch)
        printf '%s' '{"results":[{"key":"demo:ONE","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}]}';;
    heartbeat-batch) printf '%s' '{"error":"forbidden"}'; exit 2;;
    release) printf '{}';;
    *) exit 99;;
esac
"#,
    );
    let paths = std::env::join_paths([path.to_owned()].into_iter().chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .unwrap();
    let name = module_path!().split_once("::").unwrap().1;
    let output = writer_proc::idle(&mut Command::new(std::env::current_exe().unwrap()))
        .args(["--exact", &format!("{name}::{test}"), "--nocapture"])
        .env(FIXTURE, path)
        .env("PATH", paths)
        .env("XDG_CONFIG_HOME", path.join("config"))
        .env("PLANGRAPH_HOST_NAME", "fixture-worker")
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", path.join("token"))
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .output()
        .unwrap();
    assert!(
        output.status.success() && path.join("verified").exists(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    None
}

/// Seed the item read by the lane guard, the launch snapshot and the writer claim step.
fn item(state: &Path, holder: &str, epoch: u64, lease: &str) {
    let row = json!({"key":"demo:ONE","epoch":epoch,"state":"claimed",
        "claimed_by":holder,"lease_until":lease,"updated_at":"r1","work_exists":{"lanes":[]}});
    fs::write(state.join("item"), row.to_string()).unwrap();
    fs::write(state.join("snapshot"), json!({"items":[row]}).to_string()).unwrap();
}

/// Build a real pinned checkout and the request card that registers against it.
fn card(repo: &Path) -> Value {
    assert!(git_test_support::command(repo)
        .args(["remote", "add", "origin", ORIGIN])
        .status()
        .unwrap()
        .success());
    let output = git_test_support::command(repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let base = std::str::from_utf8(&output.stdout).unwrap().trim();
    json!({"repo":repo, "push_ref":"refs/heads/lane/fixture",
        "batch_steps":{"repo":"example/repo","base":base,"origin":ORIGIN}})
}

/// Register through the same native lane-admit request the adapter sends.
fn register(state: &Path, card: &Value, prompt: &str, run: &str) -> Result<Value, String> {
    let request = json!({"card":card,"prompt":prompt,"launch":{"places":4,
        "admission_until":crate::lane_admit::test_registration_cutoff(),
        "record":{"run_id":run,"status":"running","run_kind":"native-codex","host":"fixture-worker",
            "repo":card["repo"],"role":"implement","started":chrono::Utc::now().timestamp()}}});
    let mut response = Vec::new();
    crate::lane_admit::execute(
        &["--state".into(), state.to_str().unwrap().into()],
        request.to_string().as_bytes(),
        &mut response,
    )?;
    let response: Value = serde_json::from_slice(&response).unwrap();
    Ok(response["registration"].clone())
}

/// A live starter can replay its first registration even when its next request gets a new ID.
#[test]
fn retry_without_batch_id_returns_the_registered_run() {
    let Some(state) = fixture("retry_without_batch_id_returns_the_registered_run") else {
        return;
    };
    let clone = git_test_support::main_checkout();
    let card = card(clone.path());
    item(&state, "fixture-holder", 7, LEASE);
    fs::write(
        state.join("item"),
        json!({"work_exists":{"lanes":[]}}).to_string(),
    )
    .unwrap();
    let first = register(&state, &card, PROMPT, RUN).unwrap();
    assert_eq!(first[1], true);
    let admission = chain_record::read::<Admission>(&state, RUN)
        .unwrap()
        .unwrap();
    assert_eq!(admission.common.items[0].revision, "r1");
    let record = &first[0];
    assert_eq!(
        register(&state, &card, PROMPT, "run-retry").unwrap(),
        json!([record, false])
    );
    assert!(!state.join("runs/run-retry").exists());
    assert!(saved_run(&state, &card, "Other\n\nPlan item: demo:ONE")
        .unwrap()
        .is_none());
    let mut other = card.clone();
    other["push_ref"] = json!("refs/heads/lane/other");
    assert!(saved_run(&state, &other, PROMPT).unwrap().is_none());
    fs::write(state.join("verified"), []).unwrap();
}

/// A different implicit launch cannot reuse a registration for the same item.
#[test]
fn independent_start_with_same_items_cannot_replay_the_admission() {
    let Some(state) = fixture("independent_start_with_same_items_cannot_replay_the_admission")
    else {
        return;
    };
    let clone = git_test_support::main_checkout();
    let card = card(clone.path());
    item(&state, "fixture-holder", 7, LEASE);
    fs::write(
        state.join("item"),
        json!({"work_exists":{"lanes":[]}}).to_string(),
    )
    .unwrap();
    assert_eq!(register(&state, &card, PROMPT, RUN).unwrap()[1], true);
    let second = "Second start\n\nPlan item: demo:ONE";
    assert!(saved_run(&state, &card, second).unwrap().is_none());
    let mut other = card.clone();
    other["push_ref"] = json!("refs/heads/lane/other");
    assert!(saved_run(&state, &other, PROMPT).unwrap().is_none());
    fs::write(state.join("verified"), []).unwrap();
}

/// A dead or expired starter gives up its admission before the new run registers.
#[test]
fn abandoned_registration_is_closed_before_replacement() {
    let Some(state) = fixture("abandoned_registration_is_closed_before_replacement") else {
        return;
    };
    for expired in [false, true] {
        let trial = tempfile::tempdir_in(&state).unwrap();
        abandoned(&state, trial.path(), expired);
    }
    fs::write(state.join("verified"), []).unwrap();
}

fn abandoned(fixture: &Path, state: &Path, expired: bool) {
    let clone = git_test_support::main_checkout();
    let card = card(clone.path());
    item(fixture, "fixture-holder", 7, LEASE);
    fs::write(
        fixture.join("item"),
        json!({"work_exists":{"lanes":[]}}).to_string(),
    )
    .unwrap();
    fs::write(fixture.join("calls"), []).unwrap();
    let first = register(state, &card, PROMPT, RUN).unwrap();
    assert_eq!(first[1], true);
    let path = run_dir(state, RUN).unwrap().join("record.json");
    let mut abandoned = first[0].clone();
    if expired {
        abandoned["registration_deadline"] = json!(0);
    } else {
        // A different start tick proves the PID has been reused.
        abandoned["registration_starter_start"] = json!(1);
        abandoned["supervisor_pid_start"] = json!(1);
    }
    pg_worker_core::run::lifecycle::publish(state, &path, &abandoned).unwrap();
    let supervisor = crate::writer_control::supervisor_guard(&path).unwrap();
    assert_eq!(
        register(state, &card, PROMPT, "run-retry").unwrap()[1],
        false
    );
    drop(supervisor);
    let error = register(state, &card, PROMPT, RUN).unwrap_err();
    assert!(error.contains("run id already exists"), "{error}");
    let mut refused = card.clone();
    refused["batch_steps"]["origin"] = json!("https://github.com/example/other.git");
    let error = register(state, &refused, PROMPT, "run-refused").unwrap_err();
    assert!(error.contains("pinned base and lane"), "{error}");
    let next = register(state, &card, PROMPT, "run-retry").unwrap();
    assert_eq!(next[1], true);
    assert_eq!(next[0]["run_id"], "run-retry");
    let old = chain_record::read::<Admission>(state, RUN)
        .unwrap()
        .unwrap();
    assert_eq!(old.common.state, "released");
    assert_eq!(
        pg_spawnd::record_file::read_json(&path).unwrap()["status"],
        "failed"
    );
    let calls = fs::read_to_string(fixture.join("calls")).unwrap();
    assert_eq!(calls.lines().filter(|call| *call == "release").count(), 1);
    assert_eq!(
        calls.lines().filter(|call| *call == "claim-batch").count(),
        2
    );
}

#[test]
fn closing_round_malformed_epochs_are_refused_before_admission() {
    let state = tempfile::tempdir().unwrap();
    let clone = git_test_support::main_checkout();
    let mut card = card(clone.path());
    card["claim_epochs"] = json!([7]);
    let error = register(state.path(), &card, "Fixture without an item", RUN).unwrap_err();
    assert!(error.contains("claim_epochs must be positive"), "{error}");
    assert!(!run_dir(state.path(), RUN).unwrap().exists());
}

/// Follow a supplied epoch through legacy startup, termination and a maintenance pass.
#[test]
fn supplied_epoch_stays_outside_the_launch_claim_lifecycle() {
    let Some(state) = fixture("supplied_epoch_stays_outside_the_launch_claim_lifecycle") else {
        return;
    };
    let clone = git_test_support::main_checkout();
    let mut card = card(clone.path());
    card["claim_epochs"] = json!({"demo:ONE":7});
    item(&state, "fixture-holder", 7, LEASE);
    let refusal = register(&state, &card, PROMPT, RUN).unwrap_err();
    assert!(refusal.contains("requires a Linux batch without supplied epochs"));
    let run = run_dir(&state, RUN).unwrap();
    assert!(!run.exists());
    let mut output = Vec::new();
    crate::lane_admit::execute(
        &["--state".into(), state.to_str().unwrap().into()],
        json!({"prompt":PROMPT,"card":card}).to_string().as_bytes(),
        &mut output,
    )
    .unwrap();
    let admitted: Value = serde_json::from_slice(&output).unwrap();
    let mut stale = card.clone();
    stale["claim_epochs"]["demo:ONE"] = json!(6);
    let error = crate::lane_admit::execute(
        &["--state".into(), state.to_str().unwrap().into()],
        json!({"prompt":PROMPT,"card":stale}).to_string().as_bytes(),
        &mut Vec::new(),
    )
    .unwrap_err();
    assert!(error.contains("lane_collision:"), "{error}");
    let mut own = card.clone();
    own.as_object_mut().unwrap().remove("claim_epochs");
    let error = register(&state, &own, PROMPT, "run-retry").unwrap_err();
    assert!(error.contains("lane_collision:"), "{error}");
    let path = run.join("record.json");
    let record = json!({"run_id":RUN,"status":"running","run_kind":"native-codex",
        "host":"fixture-worker","role":"implement","repo":card["repo"]});
    let request = run.join("native-request.json");
    let write = pg_worker_core::run::record_io::atomic_write_private;
    ensure_private_dir(&run).unwrap();
    write(&path, record.to_string().as_bytes()).unwrap();
    write(
        &request,
        json!({"record":record,"card":admitted,"record_path":path,"prompt":PROMPT})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    let saved = pg_spawnd::record_file::read_json(&request).unwrap();
    assert_eq!(saved["card"]["claim_epochs"], card["claim_epochs"]);
    assert!(saved["card"].get("admission_run_id").is_none());
    let maintenance = || {
        maintain(&state, RUN, &path, chrono::Utc::now(), |_| {
            panic!("a supplied epoch is outside launch claim maintenance")
        })
        .unwrap();
    };
    maintenance();
    crate::native_writer_host::execute(vec![request.to_str().unwrap().to_owned()]).unwrap();
    let record = pg_spawnd::record_file::read_json(&path).unwrap();
    assert!(
        record["reason"].as_str().unwrap().contains("disk_low"),
        "{record}"
    );
    assert!(record["ended"].is_number(), "{record}");
    assert!(record["batch_steps_file"].is_null());
    maintenance();
    assert!(chain_record::read::<Admission>(&state, RUN)
        .unwrap()
        .is_none());
    assert_eq!(
        fs::read_to_string(state.join("calls")).unwrap(),
        "show\nshow\nshow\n"
    );
    fs::write(state.join("verified"), []).unwrap();
}

/// Batch-step registration rejects a multi-item roster before Keeper claims are taken.
#[test]
fn batch_step_registration_refuses_multiple_items() {
    let state = tempfile::tempdir().unwrap();
    let error = register(
        state.path(),
        &json!({"batch_steps":{}}),
        "Plan item: demo:ONE\nPlan item: demo:TWO",
        RUN,
    )
    .unwrap_err();
    assert!(error.contains("exactly one item"), "{error}");
}
