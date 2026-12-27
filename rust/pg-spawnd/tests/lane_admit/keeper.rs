#[cfg(target_os = "linux")]
use super::lane_request_with;
use super::{binary, lane_admit_with};
use pg_worker_core::git_test_support::{command, main_checkout};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

/// Reply to the production Keeper request and reject any token supplied as an argument.
fn keeper_admit(answer: &str, card: Value) -> Result<Value, String> {
    let state = tempfile::tempdir().unwrap();
    let token = state.path().join("token");
    fs::write(&token, "fixture-token").unwrap();
    pg_worker_core::executable_test_support::write_ready_script(
        state.path(),
        "curl",
        r#"#!/bin/sh
        IFS= read -r header || exit 91
        cat >/dev/null
        for arg do case "$arg" in *fixture-token*) exit 90;; esac; done
        test "$header" = 'header = "Authorization: Bearer fixture-token"' || exit 92
        printf '%s' "$FIXTURE_KEEPER_REPLY"
        "#,
    );
    lane_admit_with(state.path(), "### demo:FREE | fixture\n", card, |cmd| {
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let paths =
            std::iter::once(state.path().to_owned()).chain(std::env::split_paths(&inherited));
        cmd.env("PATH", std::env::join_paths(paths).unwrap())
            .env("PG_URL", "http://127.0.0.1")
            .env("PG_TOKEN_FILE", token)
            .env("FIXTURE_KEEPER_REPLY", answer);
    })
}

#[test]
fn keeper_open_lane_not_in_local_refs_refuses_naming_it() {
    let error = keeper_admit(r#"{"work_exists":{"lanes":["lane/other"]}}"#, json!({})).unwrap_err();
    assert!(
        error.contains("demo:FREE is held by live lane lane/other (keeper)"),
        "{error}"
    );
}

#[test]
fn keeper_collision_requires_a_reason_and_returns_the_applied_override() {
    let answer = r#"{"work_exists":{"lanes":["lane/other"]}}"#;
    let error = keeper_admit(answer, json!({"lane_override_reason":"  "})).unwrap_err();
    assert!(error.contains("requires a nonblank single-line reason"));
    let card = keeper_admit(
        answer,
        json!({
            "lane_override_reason":"  approved parallel repair  ",
            "lane_override":"untrusted",
        }),
    )
    .unwrap();
    assert_eq!(card["lane_override"], "approved parallel repair");
}

#[test]
fn a_claimed_key_is_refused_naming_its_holder_unless_the_launch_presents_that_claim() {
    let answer = r#"{"work_exists":{"lanes":[]},"state":"claimed","epoch":3,
        "claimed_by":"fixture-other","lease_until":"2030-01-01T00:00:00Z"}"#;
    for card in [json!({}), json!({"claim_epochs":{"demo:FREE":2}})] {
        let error = keeper_admit(answer, card).unwrap_err();
        assert!(
            error.starts_with("lane_collision: demo:FREE is held by live lane claim of fixture-other (epoch 3, lease until 2030-01-01T00:00:00Z, run not known yet)"),
            "{error}"
        );
    }
    let lapsed = answer.replace("2030-01-01", "2020-01-01");
    keeper_admit(&lapsed, json!({"claim_epochs":{"demo:FREE":3}})).unwrap_err();
    let adopted = keeper_admit(answer, json!({"claim_epochs":{"demo:FREE":3}})).unwrap();
    assert_eq!(adopted["claim_epochs"]["demo:FREE"], 3);
    assert_eq!(adopted["lane_override"], Value::Null);
    let overridden = keeper_admit(
        answer,
        json!({"lane_override_reason":"deliberate second lane"}),
    )
    .unwrap();
    assert_eq!(overridden["lane_override"], "deliberate second lane");
    assert!(keeper_admit(answer, json!({"claim_epochs":[3]}))
        .unwrap_err()
        .contains("claim_epochs must be"));
}

/// Persist an adopted claim using the timestamp from the live Keeper snapshot.
#[cfg(target_os = "linux")]
#[test]
fn launch_admission_records_the_keeper_item_revision() {
    use pg_worker_core::{executable_test_support::write_ready_script, run::chain_record};

    let state = tempfile::tempdir().unwrap();
    let repo = main_checkout();
    let origin = "git@example.invalid:fixture/repo.git";
    assert!(command(repo.path())
        .args(["remote", "add", "origin", origin])
        .status()
        .unwrap()
        .success());
    let base = command(repo.path())
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert!(base.status.success());
    let base = std::str::from_utf8(&base.stdout).unwrap().trim();
    let token = state.path().join("token");
    fs::write(&token, "fixture-token").unwrap();

    // Store._show exposes the claim identity and deadline. snapshot_filter adds updated_at.
    let show = json!({"key":"demo:FREE", "state":"claimed", "epoch":3,
        "claimed_by":"fixture-holder", "lease_until":"2099-01-01T00:00:00Z",
        "work_exists":{"lanes":[]}});
    let revision = "2026-12-26T11:20:30Z";
    let snapshot = json!({"items":[{"key":"demo:FREE", "state":"claimed", "epoch":3,
        "claimed_by":"fixture-holder", "lease_until":"2099-01-01T00:00:00Z",
        "updated_at":revision}]});
    write_ready_script(
        state.path(),
        "pg",
        r#"#!/bin/sh
        case "$*" in
          'whoami --json') printf '%s' '{"name":"fixture-holder","role":"router","projects":[],"family":null}' ;;
          'show --json demo:FREE') printf '%s' "$FIXTURE_SHOW" ;;
          'release --json demo:FREE') touch "$FIXTURE_RELEASED"; printf '{}' ;;
          *) exit 90 ;;
        esac
        "#,
    );
    write_ready_script(
        state.path(),
        "curl",
        r#"#!/bin/sh
        IFS= read -r header || exit 91
        test "$header" = 'header = "Authorization: Bearer fixture-token"' || exit 92
        for last do :; done
        case "$last" in
          */v1/show) printf '%s' "$FIXTURE_SHOW" ;;
          */v1/snapshot) printf '%s' "$FIXTURE_SNAPSHOT" ;;
          *) exit 93 ;;
        esac
        "#,
    );
    let card = json!({"repo":repo.path(), "push_ref":"refs/heads/lane/fixture", "batch_id":"borrowed",
        "claim_epochs":{"demo:FREE":3},
        "batch_steps":{"repo":"fixture/repo", "base":base, "origin":origin}});
    let send = |request, snapshot: &Value| {
        lane_request_with(state.path(), request, |cmd| {
            let inherited = std::env::var_os("PATH").unwrap_or_default();
            let paths =
                std::iter::once(state.path().to_owned()).chain(std::env::split_paths(&inherited));
            cmd.env("PATH", std::env::join_paths(paths).unwrap())
                .env("PG_URL", "http://127.0.0.1")
                .env("PG_TOKEN_FILE", &token)
                .env("FIXTURE_SHOW", show.to_string())
                .env("FIXTURE_SNAPSHOT", snapshot.to_string())
                .env("FIXTURE_RELEASED", state.path().join("released"));
        })
    };
    let admit = |run, card: Value, snapshot: &Value| {
        send(
            json!({"card":card, "prompt":"### demo:FREE | Fixture",
            "launch":{"places":1, "record":{"run_id":run, "role":"implement",
                "run_kind":"native-codex", "status":"running", "repo":repo.path()}}}),
            snapshot,
        )
    };
    let admitted = admit("run-first", card.clone(), &snapshot).unwrap();
    let run = admitted["registration"][0]["run_id"].as_str().unwrap();
    assert_eq!(admitted["registration"][1], true);
    let receipt = chain_record::read::<chain_record::Admission>(state.path(), run)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.common.items[0].revision, revision);
    assert_eq!(receipt.detail.epochs["demo:FREE"], 3);
    assert!(receipt.detail.launch_claimed.unwrap().is_empty());

    let mut record = admitted["registration"][0].clone();
    record["status"] = json!("failed");
    record["reason"] = json!("native worker launch failed");
    record["ended"] = json!(1);
    send(json!({"launch":{"abort":record}}), &snapshot).unwrap();
    assert!(
        !state.path().join("released").exists(),
        "abort released a caller epoch"
    );

    let mut changed = snapshot.clone();
    changed["items"][0]["epoch"] = json!(4);
    let error = admit("run-second", card.clone(), &changed).unwrap_err();
    assert!(
        error.contains("does not match the admitted claimant and epoch"),
        "{error}"
    );

    // Simulate interruption between the claim receipt and registration publication.
    admit("run-orphan", card.clone(), &snapshot).unwrap();
    fs::remove_file(state.path().join("runs/run-orphan/record.json")).unwrap();
    let mut retry = card;
    retry.as_object_mut().unwrap().remove("claim_epochs");
    let error = admit("run-retry", retry, &snapshot).unwrap_err();
    assert!(error.contains("lane_collision:"), "{error}");
    assert!(
        !state.path().join("released").exists(),
        "retry released a caller epoch"
    );
    let orphan = chain_record::read::<chain_record::Admission>(state.path(), "run-orphan")
        .unwrap()
        .unwrap();
    assert_eq!(orphan.common.state, "released");
}

/// A slow claim leaves another batch free to register, with one claim for its concurrent callers.
#[cfg(target_os = "linux")]
#[test]
fn slow_claim_and_replayed_callers_share_the_last_place() {
    use pg_worker_core::{executable_test_support::write_ready_script, run::chain_record};
    use std::time::{Duration, Instant};

    let state = tempfile::tempdir().unwrap();
    let repo = main_checkout();
    let origin = "git@example.invalid:fixture/repo.git";
    assert!(command(repo.path())
        .args(["remote", "add", "origin", origin])
        .status()
        .unwrap()
        .success());
    let base = command(repo.path())
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let base = std::str::from_utf8(&base.stdout).unwrap().trim();
    let token = state.path().join("token");
    fs::write(&token, "fixture-token").unwrap();
    write_ready_script(
        state.path(),
        "curl",
        r#"#!/bin/sh
for last do :; done
case "$last" in
  */v1/show) printf '%s' '{"work_exists":{"lanes":[]}}' ;;
  */v1/snapshot) printf '%s' "$FIXTURE_SNAPSHOT" ;;
  *) exit 93 ;;
esac
"#,
    );
    write_ready_script(
        state.path(),
        "pg",
        r#"#!/bin/sh
case "$1" in
  whoami) printf '%s' '{"name":"fixture-holder"}' ;;
  claim-batch)
    printf '%s\n' "$3" >> "$FIXTURE_STATE/claims"
    if [ "$3" = demo:SLOW ]; then
      touch "$FIXTURE_STATE/slow-entered"
      until [ -f "$FIXTURE_STATE/slow-resume" ]; do sleep 0.05; done
    fi
    printf '{"results":[{"key":"%s","epoch":3,"lease_until":"2099-01-01T00:00:00Z"}]}' "$3"
    ;;
  release)
    test "$PG_EPOCH" = 3 || exit 91
    printf '%s\n' "$3" >> "$FIXTURE_STATE/releases"
    printf '{}'
    ;;
  *) exit 99 ;;
esac
"#,
    );
    let rows = ["demo:SLOW", "demo:FAST"].map(|key| {
        json!({
            "key":key, "state":"claimed", "epoch":3, "claimed_by":"fixture-holder",
            "lease_until":"2099-01-01T00:00:00Z", "updated_at":"2026-12-26T11:20:30Z",
        })
    });
    let snapshot = json!({"items":rows});
    let path = std::env::var_os("PATH").unwrap_or_default();
    let paths = std::env::join_paths(
        std::iter::once(state.path().to_owned()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    let launch = |run, batch, item| {
        let request = json!({"prompt":format!("Plan item: demo:{item}"),
            "card":{"repo":repo.path(),"batch_id":batch,"push_ref":format!("refs/heads/lane/{batch}"),
                "batch_steps":{"repo":"fixture/repo","base":base,"origin":origin}},
            "launch":{"places":1,"record":{"run_id":run,"run_kind":"native-codex",
                "role":"implement","status":"running","repo":repo.path()}}});
        lane_request_with(state.path(), request, |cmd| {
            cmd.env("PATH", &paths)
                .env("PG_URL", "http://127.0.0.1")
                .env("PG_TOKEN_FILE", &token)
                .env("FIXTURE_STATE", state.path())
                .env("FIXTURE_SNAPSHOT", snapshot.to_string());
        })
    };
    // Resolve the checkout's CLI before measuring how long either launch waits on Keeper.
    let _ = binary::spawnd();
    std::thread::scope(|scope| {
        let slow = scope.spawn(|| launch("run-slow", "slow", "SLOW"));
        let deadline = Instant::now() + Duration::from_secs(15);
        while !state.path().join("slow-entered").exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let entered = state.path().join("slow-entered").exists();
        let first = scope.spawn(|| launch("run-fast", "fast", "FAST"));
        let second = scope.spawn(|| launch("run-fast", "fast", "FAST"));
        let deadline = Instant::now() + Duration::from_secs(15);
        while !(first.is_finished() && second.is_finished()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let fast_finished = first.is_finished() && second.is_finished();
        fs::write(state.path().join("slow-resume"), "").unwrap();
        assert!(
            entered && fast_finished,
            "fast launches waited on the slow Keeper request"
        );
        let first = first.join().unwrap().unwrap();
        let second = second.join().unwrap().unwrap();
        assert_eq!(first["registration"][0], second["registration"][0]);
        assert_ne!(first["registration"][1], second["registration"][1]);
        let refused = slow.join().unwrap().unwrap_err();
        assert!(refused.starts_with("no_writer_place:"), "{refused}");
        assert!(!refused.contains("claim release failed"), "{refused}");
    });
    assert_eq!(
        fs::read_to_string(state.path().join("claims")).unwrap(),
        "demo:SLOW\ndemo:FAST\n"
    );
    assert_eq!(
        fs::read_to_string(state.path().join("releases")).unwrap(),
        "demo:SLOW\n"
    );
    assert!(!state.path().join("runs/run-slow/record.json").exists());
    let released = chain_record::read::<chain_record::Admission>(state.path(), "run-slow")
        .unwrap()
        .unwrap();
    assert_eq!(released.common.state, "released");
    assert_eq!(
        released.detail.launch_claimed.unwrap(),
        ["demo:SLOW".into()].into()
    );
    assert_eq!(
        pg_worker_core::run::lifecycle::page(state.path(), 0).unwrap()["rows"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let path = state.path().join("runs/run-fast/record.json");
    let mut failure = pg_spawnd::record_file::read_json(&path).unwrap();
    failure["status"] = json!("failed");
    failure["reason"] = json!("native worker launch failed");
    failure["ended"] = json!(1);
    lane_request_with(state.path(), json!({"launch":{"abort":failure}}), |cmd| {
        cmd.env("PATH", &paths).env("FIXTURE_STATE", state.path());
    })
    .unwrap();
    assert_eq!(
        fs::read_to_string(state.path().join("releases")).unwrap(),
        "demo:SLOW\ndemo:FAST\n"
    );
}

#[test]
fn keeper_unknown_answer_refuses_unless_override() {
    for answer in [
        r#"{"work_exists":{"lanes":null}}"#,
        "invalid JSON",
        r#"{"work_exists":{"lanes":[7]}}"#,
    ] {
        assert!(keeper_admit(answer, json!({}))
            .unwrap_err()
            .starts_with("keeper_lanes_unknown:"));
        let error = keeper_admit(
            answer,
            json!({"lane_override_reason":"deliberate second lane"}),
        )
        .unwrap_err();
        assert!(error.starts_with("keeper_lanes_unknown:"), "{error}");
    }
}

#[test]
fn own_branch_is_not_a_collision() {
    let repo = main_checkout();
    assert!(command(repo.path())
        .args(["switch", "-qc", "lane/self"])
        .status()
        .unwrap()
        .success());
    let card = keeper_admit(
        r#"{"work_exists":{"lanes":["lane/self"]}}"#,
        json!({"repo":repo.path()}),
    )
    .unwrap();
    assert_eq!(card["item_keys"], json!(["demo:FREE"]));
}

#[test]
fn token_not_in_argv() {
    let error = keeper_admit(
        r#"{"work_exists":{"lanes":["lane/authenticated"]}}"#,
        json!({}),
    )
    .unwrap_err();
    assert!(error.starts_with("lane_collision:"), "{error}");
}

#[test]
fn no_pg_url_is_local_only() {
    let state = tempfile::tempdir().unwrap();
    let repo = main_checkout();
    let output = Command::new(binary::spawnd())
        .current_dir(repo.path())
        .args(["lane-admit", "--state"])
        .arg(state.path())
        .env_remove("PG_URL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            let request = json!({"prompt":"### demo:FREE | fixture","card":{}});
            child
                .stdin
                .take()
                .unwrap()
                .write_all(request.to_string().as_bytes())?;
            child.wait_with_output()
        })
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("local-only"));
}
