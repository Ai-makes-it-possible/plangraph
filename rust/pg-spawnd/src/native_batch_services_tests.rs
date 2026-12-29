use super::*;
use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::json;
use std::{fs, path::Path};

const HEAD: &str = "1111111111111111111111111111111111111111";
const LEASE: &str = "2099-01-01T00:00:00Z";

fn fixture(path: &Path) -> Services {
    Services {
        repo: "demo/repo".into(),
        base: HEAD.into(),
        run_id: "run-fixture".into(),
        repo_dir: path.into(),
        tool_path: format!("{}:/usr/bin:/bin", path.display()),
        claim_path: path.join("claim.json"),
    }
}

/// Replaying a rolled-back Keeper request must leave the checkpoint absent.
#[test]
fn closing_round_returns_grants_and_does_not_checkpoint_their_replay() {
    let dir = tempfile::tempdir().unwrap();
    let mut services = fixture(dir.path());
    services.claim_path = dir.path().join("checkpoint/claim.json");
    write_private_executable(
        dir.path().join("pg"),
        format!(
            r#"#!/bin/sh
live='{{"results":[{{"key":"demo:ONE","epoch":17,"lease_until":"{LEASE}"}},{{"key":"demo:TWO","epoch":18,"lease_until":"{LEASE}"}}]}}'
case "$1" in
claim-batch)
  if [ ! -e requested ]; then touch checkpoint; fi
  printf '%s\n' "$PG_IDEMPOTENCY_KEY" >> requested
  printf '%s\n' "$live";;
heartbeat-batch)
  if [ -e released ]; then
    printf '%s\n' '{{"results":[{{"key":"demo:ONE","error":"bad_state"}},{{"key":"demo:TWO","error":"bad_state"}}]}}'
    exit 2
  fi
  printf '%s\n' "$live";;
release) printf '%s %s\n' "$3" "$PG_EPOCH" >> released; printf '{{}}';;
*) exit 99;;
esac
"#,
        ),
    );
    let items = ["demo:ONE".into(), "demo:TWO".into()];
    let error = services.claim(&items).unwrap_err();
    assert!(error.contains("cannot save batch claim"), "{error}");
    assert_eq!(
        fs::read_to_string(dir.path().join("released")).unwrap_or_default(),
        "demo:ONE 17\ndemo:TWO 18\n",
        "{error}"
    );
    assert!(!services.claim_path.exists());

    // The write failure is no longer present, but the process stopped before journaling it.
    fs::remove_file(dir.path().join("checkpoint")).unwrap();
    let error = services.claim(&items).unwrap_err();
    assert!(error.contains("did not renew every saved epoch"), "{error}");
    let requests = fs::read_to_string(dir.path().join("requested")).unwrap();
    let requests: Vec<_> = requests.lines().collect();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0], requests[1]);
    assert!(!services.claim_path.exists());
}

#[test]
fn native_batch_claim_replays_and_releases_only_acknowledged_epochs() {
    let dir = tempfile::tempdir().unwrap();
    let services = fixture(dir.path());
    let deadline = Instant::now() + Duration::from_secs(45);
    write_private_executable(dir.path().join("pg"), format!(
        "#!/bin/sh\ncase \"$1\" in\nclaim-batch)\n  printf '%s\\n' \"$PG_IDEMPOTENCY_KEY\" >> claim-keys\n  if [ ! -e delivered ]; then printf '%s\\n' \"$PG_IDEMPOTENCY_KEY\" > delivered; exit 1; fi\n  if [ \"$PG_IDEMPOTENCY_KEY\" = \"$(cat delivered)\" ]; then\n    printf '%s\\n' '{{\"results\":[{{\"key\":\"demo:ONE\",\"epoch\":17,\"lease_until\":\"{LEASE}\"}},{{\"key\":\"demo:TWO\",\"error\":\"denied\"}}]}}'; exit 2\n  fi\n  printf '%s\\n' '{{\"results\":[{{\"key\":\"demo:ONE\",\"epoch\":18,\"lease_until\":\"{LEASE}\"}},{{\"key\":\"demo:TWO\",\"epoch\":19,\"lease_until\":\"{LEASE}\"}}]}}';;\nrelease) printf '%s %s\\n' \"$3\" \"$PG_EPOCH\" >> released; printf '{{}}\\n';;\n*) exit 99;;\nesac\n",
    ));
    let items = vec!["demo:ONE".into(), "demo:TWO".into()];
    let request = Services::new_claim_request();
    assert!(services
        .request_claim(&items, &request, Some(deadline))
        .unwrap_err()
        .contains("unknown"));
    assert!(!dir.path().join("released").exists());
    let refused = services
        .request_claim(&items, &request, Some(deadline))
        .unwrap();
    assert!(matches!(refused.refusal, Some(ClaimRefusal::Denied(_))));
    for grant in refused.grants {
        services.release(&grant, Some(deadline)).unwrap();
    }
    let granted = services
        .request_claim(&items, &Services::new_claim_request(), Some(deadline))
        .unwrap();
    assert!(granted.refusal.is_none());
    let grants = granted.grants;
    assert_eq!(
        grants.iter().map(|grant| grant.epoch).collect::<Vec<_>>(),
        [18, 19]
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("released")).unwrap(),
        "demo:ONE 17\n"
    );
    let keys = fs::read_to_string(dir.path().join("claim-keys")).unwrap();
    let keys: Vec<_> = keys.lines().collect();
    assert_eq!(keys.len(), 3);
    assert_eq!(keys[0], keys[1]);
    assert_ne!(keys[1], keys[2]);
}

#[test]
/// A claim lost between admission and acquisition identifies the live Keeper claim.
fn batch_claim_collision_identifies_the_holder_without_a_run_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let services = fixture(dir.path());
    let deadline = Instant::now() + Duration::from_secs(45);
    write_private_executable(dir.path().join("pg"), format!(
        "#!/bin/sh\n         case \"$1\" in\n         claim-batch) printf '%s\\n' '{{\"results\":[{{\"key\":\"demo:ONE\",\"error\":\"conflict\",\"msg\":\"demo:ONE already claimed\"}}]}}'; exit 2;;\n         show) test \"$3\" = demo:ONE || exit 98; printf '%s\\n' '{{\"key\":\"demo:ONE\",\"state\":\"claimed\",\"claimed_by\":\"fixture-holder\",\"epoch\":17,\"lease_until\":\"{LEASE}\"}}';;\n         *) exit 99;;\n         esac\n",
    ));
    let answer = services
        .request_claim(
            &["demo:ONE".into()],
            &Services::new_claim_request(),
            Some(deadline),
        )
        .unwrap();
    assert!(answer.grants.is_empty());
    let error = services.claim_refusal(answer.refusal.unwrap(), deadline);
    assert_eq!(
        error,
        format!(
            "lane_collision: demo:ONE is held by claim of fixture-holder (epoch 17, lease until {LEASE}, run not known yet)"
        )
    );
}

#[test]
fn refused_release_falls_back_to_the_keeper_show_verb_without_flags() {
    let dir = tempfile::tempdir().unwrap();
    let services = fixture(dir.path());
    let deadline = Instant::now() + Duration::from_secs(45);
    write_private_executable(dir.path().join("pg"), format!(
        "#!/bin/sh\n         case \"$1\" in\n         claim-batch) printf '%s\\n' '{{\"results\":[{{\"key\":\"demo:ONE\",\"epoch\":17,\"lease_until\":\"{LEASE}\"}}]}}'; exit 2;;\n         release) exit 1;;\n         show) test \"$3\" = demo:ONE || exit 98; test \"$4\" = --live && exit 97; printf '%s\\n' '{{\"key\":\"demo:ONE\",\"epoch\":18,\"state\":\"free\"}}';;\n         *) exit 99;;\n         esac\n",
    ));
    let items = vec!["demo:ONE".into()];
    // The epoch already advanced, so `release` refuses; `show` must confirm the release
    // without the `--live` flag the keeper CLI does not have.
    let answer = services
        .request_claim(&items, &Services::new_claim_request(), Some(deadline))
        .unwrap();
    assert!(answer.refusal.is_some());
    assert_eq!(answer.grants[0].epoch, 17);
    services.release(&answer.grants[0], Some(deadline)).unwrap();
}

#[test]
fn a_saved_held_claim_is_renewed_through_the_keeper_heartbeat() {
    let dir = tempfile::tempdir().unwrap();
    let services = fixture(dir.path());
    write_private_executable(dir.path().join("pg"), format!(
        "#!/bin/sh\n         case \"$1\" in\n         heartbeat-batch) printf '%s\\n' '{{\"results\":[{{\"key\":\"demo:ONE\",\"epoch\":17,\"lease_until\":\"{LEASE}\"}}]}}';;\n         *) exit 99;;\n         esac\n",
    ));
    let grants = vec![Grant {
        key: "demo:ONE".into(),
        epoch: 17,
    }];
    fs::write(
        &services.claim_path,
        json!({"status":"held", "grants":grants}).to_string(),
    )
    .unwrap();
    let items = vec!["demo:ONE".into()];
    let claim = services.claim(&items).unwrap();
    services.renew(&items, &claim).unwrap();
    let other = Claim {
        claim: "0".repeat(64),
    };
    assert!(services.renew(&items, &other).is_err());
}

/// An unresolved heartbeat keeps the old grant for a later attempt, even after a real timeout.
#[test]
fn standalone_claim_retries_the_same_epoch_after_timeout_or_outage() {
    for fault in ["timeout", "unreachable"] {
        let dir = tempfile::tempdir().unwrap();
        let services = fixture(dir.path());
        let grants = [Grant {
            key: "demo:ONE".into(),
            epoch: 17,
        }];
        let saved = json!({"status":"held","grants":grants}).to_string();
        fs::write(&services.claim_path, &saved).unwrap();
        write_private_executable(
            dir.path().join("pg"),
            format!(
                r#"#!/bin/sh
case "$1" in
heartbeat-batch)
  test "$3 $4 $5" = '--claim demo:ONE 17' || exit 97
  if [ ! -e retry ]; then {fault}; fi
  printf '%s\n' '{{"results":[{{"key":"demo:ONE","epoch":17,"lease_until":"{LEASE}"}}]}}';;
*) touch unexpectedly-mutated; exit 99;;
esac
"#,
                fault = if fault == "timeout" {
                    "sleep 10"
                } else {
                    "echo Keeper unreachable >&2; exit 1"
                },
            ),
        );
        let items = ["demo:ONE".into()];
        let error = services
            .claim_until(&items, Some(Instant::now() + Duration::from_millis(250)))
            .unwrap_err();
        assert!(
            error.contains(if fault == "timeout" {
                "timed out"
            } else {
                "Keeper unreachable"
            }),
            "{error}"
        );
        assert_eq!(fs::read_to_string(&services.claim_path).unwrap(), saved);
        fs::write(dir.path().join("retry"), []).unwrap();
        let claim = services.claim(&items).unwrap();
        assert_eq!(claim.claim, Services::claim_digest(&grants).unwrap().claim);
        assert!(!dir.path().join("unexpectedly-mutated").exists());
    }
}
