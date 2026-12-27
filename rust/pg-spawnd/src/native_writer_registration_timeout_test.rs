//! Exercise registration rollback after Keeper grants a claim but its reply misses the cutoff.
use super::*;
use pg_worker_core::{executable_test_support::write_private_executable, git_test_support};
use std::{fs, process::Command};

/// A timed-out registration recovers its exact request and returns the acquired epoch.
#[test]
fn timed_out_registration_returns_the_claim_when_keeper_answers() {
    const FIXTURE: &str = "PG_REGISTRATION_TIMEOUT_FIXTURE";
    let Some(state) = env::var_os(FIXTURE) else {
        let state = tempfile::tempdir().unwrap();
        let paths = env::join_paths(
            std::iter::once(state.path().to_owned())
                .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
        )
        .unwrap();
        write_private_executable(
            state.path().join("pg"),
            r#"#!/bin/sh
case "$1" in
whoami) printf '%s' '{"name":"fixture"}';;
claim-batch)
    if [ ! -f held ]; then
        printf '%s' "$PG_IDEMPOTENCY_KEY" > request
        touch held
        exec sleep 120
    fi
    test "$PG_IDEMPOTENCY_KEY" = "$(cat request)" || exit 98
    printf '%s' '{"results":[{"key":"demo:ONE","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}]}';;
release)
    test "$PG_EPOCH" = 7 && test "$3" = demo:ONE || exit 97
    rm held
    printf '{}';;
*) exit 99;;
esac
"#,
        );
        let test = format!(
            "{module}::timed_out_registration_returns_the_claim_when_keeper_answers",
            module = module_path!().split_once("::").unwrap().1
        );
        let output = Command::new(env::current_exe().unwrap())
            .args(["--exact", &test])
            .env(FIXTURE, state.path())
            .env("PATH", paths)
            .env_remove(crate::adapter::BATCH_ADAPTER_UNTIL)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(state.path().join("verified").is_file(), "{output:?}");
        return;
    };
    let state = Path::new(&state);
    let clone = git_test_support::main_checkout();
    let repo = clone.path();
    let origin = "https://github.com/example/repo.git";
    assert!(git_test_support::command(repo)
        .args(["remote", "add", "origin", origin])
        .status()
        .unwrap()
        .success());
    let base = git_test_support::command(repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let base = std::str::from_utf8(&base.stdout).unwrap().trim();
    let request = json!({
        "record":{"run_id":"run-timeout"},
        "prompt":"Plan item: demo:ONE",
        "card":{"repo":repo, "push_ref":"refs/heads/lane/fixture",
            "batch_steps":{"repo":"example/repo","base":base,"origin":origin}}
    });
    let args = serde_json::from_value(request.clone()).unwrap();
    let now = Instant::now();
    let deadline = super::super::AdmissionDeadline {
        work: now + Duration::from_secs(5),
        // Keeper replay and release need their own margin when the test runner is busy.
        end: now + Duration::from_secs(65),
    };
    let error = register_before(
        state,
        &request,
        &args,
        |_, args, _| {
            let mut args = args.clone();
            args.get_mut("card").unwrap()["item_keys"] = json!(["demo:ONE"]);
            Ok(args)
        },
        true,
        deadline,
    )
    .unwrap_err();
    assert!(error.contains("timed out"), "{error}");
    assert!(repo.join("request").is_file());
    assert!(!repo.join("held").exists());
    let directory = run_dir(state, "run-timeout").unwrap();
    assert!(!directory.join("pending-batch-claim.json").exists());
    assert!(!directory.join("record.json").exists());
    assert!(Instant::now() < deadline.end);
    fs::write(state.join("verified"), []).unwrap();
}
