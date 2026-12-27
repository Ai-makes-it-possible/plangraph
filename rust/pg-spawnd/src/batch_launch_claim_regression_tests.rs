use super::super::claim_watch::{maintain, KEEPER_CLAIM_ENDED};
use super::*;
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
    fs::write(path.join("login"), "fixture-holder").unwrap();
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
    crate::native_writer_host::batch_services::tests::write_keeper_fixture(
        path,
        r#"#!/bin/sh
cd "$PG_LAUNCH_CLAIM_FIXTURE" || exit 99
printf '%s\n' "$1" >> calls
case "$1" in
    whoami) printf '{"name":"%s"}' "$(cat login)";;
    show) cat item;;
    claim-batch)
        if [ "$(cat login)" = fixture-holder ]; then
            printf '%s' '{"results":[{"key":"demo:ONE","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}]}'
        else
            printf '%s' '{"error":"forbidden"}'; exit 2
        fi;;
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
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("{name}::{test}"), "--nocapture"])
        .env(FIXTURE, path)
        .env("PATH", paths)
        .env("XDG_CONFIG_HOME", path.join("config"))
        .env("PLANGRAPH_HOST_NAME", "fixture-worker")
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", path.join("token"))
        .env_remove(crate::adapter::BATCH_ADAPTER_UNTIL)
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
    json!({"repo":repo, "push_ref":"refs/heads/lane/fixture", "claim_epochs":{"demo:ONE":7},
        "batch_steps":{"repo":"example/repo","base":base,"origin":ORIGIN}})
}

/// Register through the same native lane-admit request the adapter sends.
fn register(state: &Path, card: &Value, prompt: &str, run: &str) -> Result<Value, String> {
    let request = json!({"card":card,"prompt":prompt,"launch":{"places":4,
        "record":{"run_id":run,"status":"running","run_kind":"native-codex","host":"fixture-worker",
            "role":"implement","started":chrono::Utc::now().timestamp()}}});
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
    let first = register(&state, &card, PROMPT, RUN).unwrap();
    assert_eq!(first[1], true);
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
    let mut card = card(clone.path());
    card.as_object_mut().unwrap().remove("claim_epochs");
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
    }
    pg_worker_core::run::lifecycle::publish(state, &path, &abandoned).unwrap();
    let supervisor = crate::writer_control::supervisor_guard(&path).unwrap();
    assert_eq!(
        register(state, &card, PROMPT, "run-retry").unwrap()[1],
        false
    );
    drop(supervisor);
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

/// Refuse a mismatched handoff and admit a live handoff with a read-only serving login.
#[test]
fn spawner_login_admits_an_orchestrator_handoff() {
    let Some(state) = fixture("spawner_login_admits_an_orchestrator_handoff") else {
        return;
    };
    let clone = git_test_support::main_checkout();
    let mut card = card(clone.path());
    fs::write(state.join("login"), "fixture-spawner").unwrap();
    item(&state, "fixture-holder", 7, LEASE);
    let error = register(&state, &card, PROMPT, RUN).unwrap_err();
    assert!(
        error.contains("demo:ONE") && error.contains("holder"),
        "{error}"
    );
    card["claimant"] = json!("someone-else");
    let error = register(&state, &card, PROMPT, RUN).unwrap_err();
    assert!(
        error.contains("demo:ONE") && error.contains("holder"),
        "{error}"
    );
    card["claimant"] = json!("fixture-holder");
    card["claim_epochs"] = json!({"demo:TWO":7});
    let error = register(&state, &card, PROMPT, RUN).unwrap_err();
    assert!(
        error.contains("demo:ONE") && error.contains("epoch"),
        "{error}"
    );
    card["claim_epochs"] = json!({"demo:ONE":7});
    for (holder, epoch, lease, reason) in [
        ("someone-else", 7, LEASE, "holder"),
        ("fixture-holder", 8, LEASE, "epoch"),
        ("fixture-holder", 7, "2000-01-01T00:00:00Z", "lease"),
    ] {
        item(&state, "fixture-holder", 7, LEASE);
        let mut row: Value =
            serde_json::from_slice(&fs::read(state.join("item")).unwrap()).unwrap();
        row["claimed_by"] = json!(holder);
        row["epoch"] = json!(epoch);
        row["lease_until"] = json!(lease);
        fs::write(state.join("snapshot"), json!({"items":[row]}).to_string()).unwrap();
        let error = register(&state, &card, PROMPT, RUN).unwrap_err();
        assert!(
            error.contains("demo:ONE") && error.contains(reason),
            "{error}"
        );
    }
    item(&state, "fixture-holder", 7, LEASE);
    let record = register(&state, &card, PROMPT, RUN).unwrap();
    assert_eq!(record[1], true);
    let admission = chain_record::read::<Admission>(&state, RUN)
        .unwrap()
        .unwrap();
    assert_eq!(admission.detail.computer, "fixture-worker");
    assert_eq!(admission.detail.claimant, "fixture-holder");
    assert_eq!(admission.detail.launch_claimed, Some(Default::default()));
    let record_path = run_dir(&state, RUN).unwrap().join("record.json");
    let make_service = |_: &Receipt<Admission>| {
        let mut service = services(
            "example/repo".into(),
            RUN,
            admission.detail.base_commit.clone(),
            RUN,
            state.clone(),
        );
        service.claim_path = record_path.with_file_name("chain").join("admission.json");
        service
    };
    make_service(&admission)
        .claim(&["demo:ONE".into()])
        .unwrap();
    let watch = || maintain(&state, RUN, &record_path, chrono::Utc::now(), make_service);
    watch().unwrap();
    fs::remove_file(state.join("item")).unwrap();
    watch().unwrap_err();
    let receipt = || {
        chain_record::read::<Admission>(&state, RUN)
            .unwrap()
            .unwrap()
    };
    assert_eq!(receipt().common.state, "admitted");
    item(&state, "fixture-holder", 7, LEASE);
    let mut ended: Value = serde_json::from_slice(&fs::read(state.join("item")).unwrap()).unwrap();
    ended["state"] = json!("open");
    fs::write(state.join("item"), ended.to_string()).unwrap();
    watch().unwrap();
    assert_eq!(receipt().common.reason.as_deref(), Some(KEEPER_CLAIM_ENDED));
    watch().unwrap();
    let mut stopped = record[0].clone();
    stopped["status"] = json!("failed");
    stopped["ended"] = json!(chrono::Utc::now().timestamp());
    stopped["reason"] = json!(KEEPER_CLAIM_ENDED);
    pg_worker_core::run::lifecycle::publish(&state, &record_path, &stopped).unwrap();

    item(&state, "fixture-holder", 7, LEASE);
    let another = register(&state, &card, PROMPT, "run-retry").unwrap();
    let mut abandoned = another[0].clone();
    let another_path = run_dir(&state, "run-retry").unwrap().join("record.json");
    abandoned["registration_deadline"] = json!(0);
    pg_worker_core::run::lifecycle::publish(&state, &another_path, &abandoned).unwrap();
    let last = register(&state, &card, PROMPT, "run-last").unwrap();
    assert_eq!(last[1], true);
    let mut failure = last[0].clone();
    failure["status"] = json!("failed");
    failure["reason"] = json!("fixture launch failed");
    let mut response = Vec::new();
    crate::lane_admit::execute(
        &["--state".into(), state.to_str().unwrap().into()],
        json!({"launch":{"abort":failure}}).to_string().as_bytes(),
        &mut response,
    )
    .unwrap();
    assert_eq!(
        chain_record::read::<Admission>(&state, "run-last")
            .unwrap()
            .unwrap()
            .common
            .state,
        "released"
    );
    let calls = fs::read_to_string(state.join("calls")).unwrap();
    assert!(
        calls.lines().all(|call| matches!(call, "whoami" | "show")),
        "{calls}"
    );
    fs::write(state.join("verified"), []).unwrap();
}

/// A daemon with a different login reads even epochs originally acquired by the writer's CLI.
#[test]
fn spawner_watches_a_cli_claim_read_only() {
    let Some(state) = fixture("spawner_watches_a_cli_claim_read_only") else {
        return;
    };
    let clone = git_test_support::main_checkout();
    let mut card = card(clone.path());
    card.as_object_mut().unwrap().remove("claim_epochs");
    item(&state, "fixture-holder", 7, LEASE);
    let live = fs::read(state.join("item")).unwrap();
    fs::write(
        state.join("item"),
        json!({"work_exists":{"lanes":[]}}).to_string(),
    )
    .unwrap();
    let record = register(&state, &card, PROMPT, RUN).unwrap();
    fs::write(state.join("item"), live).unwrap();
    fs::write(state.join("login"), "fixture-spawner").unwrap();
    fs::write(state.join("calls"), []).unwrap();
    let path = run_dir(&state, RUN).unwrap().join("record.json");
    let make_service = |row: &Receipt<Admission>| {
        services(
            "example/repo".into(),
            RUN,
            row.detail.base_commit.clone(),
            RUN,
            state.clone(),
        )
    };
    maintain(&state, RUN, &path, chrono::Utc::now(), make_service).unwrap();
    let mut failed = record[0].clone();
    failed["status"] = json!("failed");
    pg_worker_core::run::lifecycle::publish(&state, &path, &failed).unwrap();
    maintain(&state, RUN, &path, chrono::Utc::now(), make_service).unwrap();
    let calls = fs::read_to_string(state.join("calls")).unwrap();
    assert!(calls.lines().any(|call| call == "show"), "{calls}");
    assert!(
        calls.lines().all(|call| matches!(call, "whoami" | "show")),
        "{calls}"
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
