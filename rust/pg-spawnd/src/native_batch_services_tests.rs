use super::*;
use pg_worker_core::executable_test_support::write_private_executable;
use std::fs;

const HEAD: &str = "1111111111111111111111111111111111111111";
const LEASE: &str = "2099-01-01T00:00:00Z";

/// Let read calls and native lease calls reach the same Keeper fixture.
pub(crate) fn write_keeper_fixture(dir: &Path, script: impl AsRef<[u8]>) {
    write_private_executable(dir.join("pg"), script);
    write_private_executable(
        dir.join("plangraph"),
        r#"#!/bin/sh
test "$1 $2 $3" = 'keeper-policy client --' || exit 89
shift 3
exec "${0%/*}/pg" "$@"
"#,
    );
}

fn fixture(path: &Path) -> Services {
    Services {
        repo: "demo/repo".into(),
        batch: "fixture".into(),
        base: HEAD.into(),
        run_id: "run-fixture".into(),
        repo_dir: path.into(),
        tool_path: format!("{}:/usr/bin:/bin", path.display()),
        claim_path: path.join("claim.json"),
        ci: path.join("ci"),
        train: path.join("train"),
    }
}

#[test]
fn native_batch_provider_exact_attempt_and_idempotent_join() {
    let dir = tempfile::tempdir().unwrap();
    let services = fixture(dir.path());
    let ci = |head| {
        format!("#!/bin/sh\ncat > ci-request\nprintf '%s\\n' '{{\"repo\":\"demo/repo\",\"head\":\"{head}\",\"pr\":7,\"classification\":\"green\",\"run\":13,\"attempt\":2}}'\n")
    };
    write_private_executable(&services.ci, ci("different"));
    assert!(services.ci_class(HEAD, 7).unwrap_err().contains("head"));
    write_private_executable(&services.ci, ci(HEAD));
    let ci = services.ci_class(HEAD, 7).unwrap();
    assert_eq!((ci.run, ci.attempt), (13, 2));
    write_private_executable(&services.train, format!(
        "#!/bin/sh\ncat > train-request\nprintf '%s\\n' \"$PG_IDEMPOTENCY_KEY\" >> train-keys\n         if [ ! -e inclusion ]; then touch inclusion; exit 1; fi\n         printf '%s\\n' '{{\"repo\":\"demo/repo\",\"batch_key\":\"fixture\",\"head\":\"{HEAD}\",\"pr\":7,\"run\":13,\"attempt\":2,\"train\":\"t1\",\"manifest\":\"m1\"}}'\n",
    ));
    assert!(services
        .train_join(HEAD, 7, &ci)
        .unwrap_err()
        .contains("exit 1"));
    let join = services.train_join(HEAD, 7, &ci).unwrap();
    assert_eq!((join.train.as_str(), join.manifest.as_str()), ("t1", "m1"));
    let keys = fs::read_to_string(dir.path().join("train-keys")).unwrap();
    let keys: Vec<_> = keys.lines().collect();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0], keys[1]);
    let request: Value =
        serde_json::from_slice(&fs::read(dir.path().join("train-request")).unwrap()).unwrap();
    assert_eq!(
        request,
        json!({"repo":"demo/repo","batch_key":"fixture","head":HEAD,"pr":7,"run":13,"attempt":2})
    );
    assert_eq!(
        fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name() == "inclusion")
            .count(),
        1
    );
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
    write_keeper_fixture(dir.path(), format!(
        "#!/bin/sh\ncase \"$1\" in\nclaim-batch)\n  case \"$PG_IDEMPOTENCY_KEY\" in v2-*) test \"$PG_CLAIM_RUN_ID\" = run-fixture || exit 94;; *) test -z \"$PG_CLAIM_RUN_ID\" || exit 95;; esac\n  printf '%s\\n' \"$PG_IDEMPOTENCY_KEY\" >> claim-keys\n  if [ ! -e delivered ]; then printf '%s\\n' \"$PG_IDEMPOTENCY_KEY\" > delivered; exit 1; fi\n  if [ \"$PG_IDEMPOTENCY_KEY\" = \"$(cat delivered)\" ]; then\n    printf '%s\\n' '{{\"results\":[{{\"key\":\"demo:ONE\",\"epoch\":17,\"lease_until\":\"{LEASE}\"}},{{\"key\":\"demo:TWO\",\"error\":\"denied\"}}]}}'; exit 2\n  fi\n  printf '%s\\n' '{{\"results\":[{{\"key\":\"demo:ONE\",\"epoch\":18,\"lease_until\":\"{LEASE}\"}},{{\"key\":\"demo:TWO\",\"epoch\":19,\"lease_until\":\"{LEASE}\"}}]}}';;\nrelease) printf '%s %s\\n' \"$3\" \"$PG_EPOCH\" >> released; printf '{{}}\\n';;\n*) exit 99;;\nesac\n",
    ));
    let items = vec!["demo:ONE".into(), "demo:TWO".into()];
    let request = key("legacy pending request");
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
        services
            .release(&grant, Some(deadline), ClaimOrigin::for_request(&request))
            .unwrap();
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
    write_keeper_fixture(dir.path(), format!(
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
    write_keeper_fixture(dir.path(), format!(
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
    services
        .release(&answer.grants[0], Some(deadline), ClaimOrigin::Launcher)
        .unwrap();
}

#[test]
fn a_saved_held_claim_is_renewed_through_the_keeper_heartbeat() {
    let dir = tempfile::tempdir().unwrap();
    let services = fixture(dir.path());
    write_keeper_fixture(dir.path(), format!(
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

/// The same launch run reaches claim, renewal and release, with the returned epoch.
#[test]
fn native_batch_lease_carries_the_run_from_start_to_return() {
    let dir = tempfile::tempdir().unwrap();
    let service = fixture(dir.path());
    write_keeper_fixture(
        dir.path(),
        format!(
            "#!/bin/sh\n\
             printf '%s %s\\n' \"$1\" \"$PG_CLAIM_RUN_ID\" >> lease-calls\n\
             case \"$1\" in\n\
               claim-batch) test \"$3\" = demo:ONE || exit 90;;\n\
               heartbeat-batch) test \"$3 $4 $5\" = '--claim demo:ONE 17' || exit 91;;\n\
               release) test \"$3 $PG_EPOCH\" = 'demo:ONE 17' || exit 92; printf '%s\\n' '{{\"key\":\"demo:ONE\"}}'; exit;;\n\
               *) exit 93;;\n\
             esac\n\
             printf '%s\\n' '{{\"results\":[{{\"key\":\"demo:ONE\",\"epoch\":17,\"lease_until\":\"{LEASE}\"}}]}}'\n"
        ),
    );
    let items = vec!["demo:ONE".to_owned()];
    let deadline = Instant::now() + Duration::from_secs(30);
    let claim = service
        .request_claim(&items, &Services::new_claim_request(), Some(deadline))
        .unwrap();
    assert!(claim.refusal.is_none());
    let grants = service
        .renewed_grants(&items, &claim.grants, ClaimOrigin::Launcher)
        .unwrap();
    service
        .release(grants[0], Some(deadline), ClaimOrigin::Launcher)
        .unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("lease-calls")).unwrap(),
        "claim-batch run-fixture\nheartbeat-batch run-fixture\nrelease run-fixture\n"
    );
}

/// An older Keeper refuses the login before granting anything to the launcher.
#[test]
fn native_batch_lease_reports_older_keeper_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let service = fixture(dir.path());
    write_keeper_fixture(
        dir.path(),
        "#!/bin/sh\nprintf '%s\\n' \"forbidden: role 'spawner' may not do this\" >&2\nexit 2\n",
    );
    let answer = service
        .request_claim(
            &["demo:ONE".into()],
            &Services::new_claim_request(),
            Some(Instant::now() + Duration::from_secs(30)),
        )
        .unwrap();
    assert!(answer.grants.is_empty());
    let Some(ClaimRefusal::Denied(reason)) = answer.refusal else {
        panic!("expected a definitive claim refusal");
    };
    assert!(reason.contains("role 'spawner' may not do this"));
}
