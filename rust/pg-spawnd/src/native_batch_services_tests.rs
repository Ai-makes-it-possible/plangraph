use super::*;
use pg_worker_core::executable_test_support::write_private_executable;
use std::fs;

const HEAD: &str = "1111111111111111111111111111111111111111";
const LEASE: &str = "2099-01-01T00:00:00Z";

/// The claim command gives the Keeper client the acquiring run.
#[test]
fn batch_claim_command_binds_the_run() {
    let root = tempfile::tempdir().unwrap();
    let service = fixture(root.path());
    write_private_executable(
        root.path().join("pg"),
        format!(
            "#!/bin/sh\ntest \"$PG_CLAIM_RUN_ID\" = run-fixture || exit 91\nprintf '%s\\n' '{{\"results\":[{{\"key\":\"demo:ONE\",\"epoch\":7,\"lease_until\":\"{LEASE}\",\"run_id\":\"run-fixture\"}}]}}'\n"
        ),
    );
    let request = Services::new_claim_request(true);
    let result = service
        .request_claim(&["demo:ONE".into()], &request, None)
        .unwrap();
    assert_eq!(result.grants[0].epoch, 7);
    assert!(result.grants[0].run_bound);
    assert!(result.refusal.is_none());
}

/// Keep the acknowledged epoch for a fenced rollback even when its run echo is invalid.
#[test]
fn batch_claim_refuses_a_missing_or_wrong_run_echo() {
    for run in [Value::Null, json!("run-other")] {
        let root = tempfile::tempdir().unwrap();
        let service = fixture(root.path());
        let mut row = json!({"key":"demo:ONE","epoch":7,"lease_until":LEASE});
        if !run.is_null() {
            row["run_id"] = run;
        }
        let answer = json!({"results":[row]});
        write_private_executable(
            root.path().join("pg"),
            format!(
                "#!/bin/sh\ntest \"$PG_CLAIM_RUN_ID\" = run-fixture || exit 91\n\
                 case \"$1\" in\nclaim-batch) printf '%s\\n' '{answer}';;\n\
                 release) printf '%s %s\\n' \"$3\" \"$PG_EPOCH\" > released; printf '{{\"key\":\"%s\"}}' \"$3\";;\n\
                 *) exit 92;;\nesac\n"
            ),
        );
        let reply = service
            .request_claim(
                &["demo:ONE".into()],
                &Services::new_claim_request(true),
                None,
            )
            .unwrap();
        assert!(matches!(reply.refusal, Some(ClaimRefusal::Denied(_))));
        assert_eq!(reply.grants.len(), 1);
        service.release(&reply.grants[0], None).unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("released")).unwrap(),
            "demo:ONE 7\n"
        );
    }
}

/// Match both the run and the epoch before accepting a run-bound renewal response.
#[test]
fn batch_renewal_requires_the_saved_run_and_epoch() {
    let root = tempfile::tempdir().unwrap();
    let service = fixture(root.path());
    let items = ["demo:ONE".to_owned()];
    let grants = [Grant {
        key: items[0].clone(),
        epoch: 7,
        run_bound: true,
    }];
    write_private_executable(
        root.path().join("pg"),
        "#!/bin/sh\ntest \"$PG_CLAIM_RUN_ID\" = run-fixture || exit 91\n\
         test \"$1\" = heartbeat-batch || exit 92\ncat reply\n",
    );
    for (epoch, run, accepted) in [
        (7, None, false),
        (7, Some("run-other"), false),
        (8, Some("run-fixture"), false),
        (7, Some("run-fixture"), true),
    ] {
        let mut row = json!({"key":"demo:ONE","epoch":epoch,"lease_until":LEASE});
        if let Some(run) = run {
            row["run_id"] = json!(run);
        }
        fs::write(
            root.path().join("reply"),
            json!({"results":[row]}).to_string(),
        )
        .unwrap();
        assert_eq!(
            service.renewed_grants(&items, &grants).is_ok(),
            accepted,
            "{epoch} {run:?}"
        );
    }
}

/// Replay standalone claims with the ordinary login's unchanged request format.
#[test]
fn standalone_claim_replays_the_ordinary_request_without_a_run_binding() {
    let root = tempfile::tempdir().unwrap();
    let service = fixture(root.path());
    write_private_executable(
        root.path().join("pg"),
        format!(
            r#"#!/bin/sh
if [ "$1" = whoami ]; then printf '%s\n' '{{"name":"fixture","role":"l1"}}'; exit 0; fi
test "$1" = claim-batch || exit 97
test -z "$PG_CLAIM_RUN_ID" || exit 91
printf '%s\n' "$PG_IDEMPOTENCY_KEY" >> keys
printf '%s\n' '{{"results":[{{"key":"demo:ONE","epoch":7,"lease_until":"{LEASE}"}}]}}'
"#,
        ),
    );
    for _ in 0..2 {
        let grants = service.claim_standalone(&["demo:ONE".into()]).unwrap();
        assert_eq!(grants[0].epoch, 7);
        assert!(!grants[0].run_bound);
    }
    let request = key("run-fixture:claim:1");
    assert_eq!(
        fs::read_to_string(root.path().join("keys")).unwrap(),
        format!("{request}\n{request}\n")
    );
}

/// A saved standalone grant must not renew a run-bound lease on resume.
#[test]
fn standalone_resume_refuses_a_saved_run_bound_grant() {
    let root = tempfile::tempdir().unwrap();
    let service = fixture(root.path());
    let grants = vec![Grant {
        key: "demo:ONE".into(),
        epoch: 7,
        run_bound: true,
    }];
    let claim = Services::claim_digest(&grants).unwrap();
    service.save_claim(&ClaimRecord::Held { grants }).unwrap();
    write_private_executable(
        root.path().join("pg"),
        "#!/bin/sh\ntouch keeper-called\nexit 99\n",
    );

    let items = ["demo:ONE".into()];
    let error = service.claim(&items).unwrap_err();
    assert!(error.contains("fresh start through the spawner"), "{error}");
    let error = service.renew(&items, &claim).unwrap_err();
    assert!(error.contains("fresh start through the spawner"), "{error}");
    assert!(!root.path().join("keeper-called").exists());
}

fn fixture(path: &Path) -> Services {
    crate::keeper_cli_fixture::bridge(path);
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
whoami) printf '%s\n' '{{"name":"fixture","role":"l1"}}';;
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
release) printf '%s %s\n' "$3" "$PG_EPOCH" >> released; printf '{{"key":"%s"}}' "$3";;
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

/// Replay unanswered requests in both saved formats and return only confirmed grants.
#[test]
fn native_batch_claim_replays_and_releases_only_acknowledged_epochs() {
    for (run_bound, expected_run, run_echo) in [
        (false, "", ""),
        (true, "run-fixture", r#","run_id":"run-fixture""#),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let services = fixture(dir.path());
        let deadline = Instant::now() + Duration::from_secs(45);
        write_private_executable(dir.path().join("pg"), format!(
            "#!/bin/sh\ntest \"${{PG_CLAIM_RUN_ID:-}}\" = \"{expected_run}\" || exit 98\ncase \"$1\" in\nclaim-batch)\n  printf '%s\\n' \"$PG_IDEMPOTENCY_KEY\" >> claim-keys\n  if [ ! -e delivered ]; then printf '%s\\n' \"$PG_IDEMPOTENCY_KEY\" > delivered; exit 1; fi\n  if [ \"$PG_IDEMPOTENCY_KEY\" = \"$(cat delivered)\" ]; then\n    printf '%s\\n' '{{\"results\":[{{\"key\":\"demo:ONE\",\"epoch\":17,\"lease_until\":\"{LEASE}\"{run_echo}}},{{\"key\":\"demo:TWO\",\"error\":\"denied\"}}]}}'; exit 2\n  fi\n  printf '%s\\n' '{{\"results\":[{{\"key\":\"demo:ONE\",\"epoch\":18,\"lease_until\":\"{LEASE}\"{run_echo}}},{{\"key\":\"demo:TWO\",\"epoch\":19,\"lease_until\":\"{LEASE}\"{run_echo}}}]}}';;\nrelease) printf '%s %s\\n' \"$3\" \"$PG_EPOCH\" >> released; printf '{{\"key\":\"%s\"}}\\n' \"$3\";;\n*) exit 99;;\nesac\n",
        ));
        let items = vec!["demo:ONE".into(), "demo:TWO".into()];
        let request = Services::new_claim_request(run_bound);
        assert!(services
            .request_claim(&items, &request, Some(deadline))
            .unwrap_err()
            .contains("unknown"));
        assert!(!dir.path().join("released").exists());
        let refused = services
            .request_claim(&items, &request, Some(deadline))
            .unwrap();
        assert!(matches!(refused.refusal, Some(ClaimRefusal::Denied(_))));
        let [grant] = refused.grants.as_slice() else {
            panic!("expected exactly one acknowledged grant");
        };
        assert_eq!(grant.key, "demo:ONE");
        assert_eq!(grant.run_bound, run_bound);
        services.release(grant, Some(deadline)).unwrap();
        let granted = services
            .request_claim(
                &items,
                &Services::new_claim_request(run_bound),
                Some(deadline),
            )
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
            &Services::new_claim_request(true),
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

/// Isolate the live Keeper login in a child while using the production read boundary.
fn live_keeper(test: &str) -> Option<Services> {
    const ROOT: &str = "PG_BATCH_SERVICE_FIXTURE";
    if let Some(path) = std::env::var_os(ROOT) {
        return Some(fixture(Path::new(&path)));
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::write(path.join("token"), "fixture-token").unwrap();
    write_private_executable(
        path.join("curl"),
        r#"#!/bin/sh
item=
for arg do
  case "$arg" in key=*) item=${arg#key=};; esac
  target=$arg
done
test "$item" = demo:ONE || exit 98
case "$target" in */v1/show) cat "$PG_BATCH_SERVICE_FIXTURE/live-item";; *) exit 99;; esac
"#,
    );
    write_private_executable(
        path.join("pg"),
        r#"#!/bin/sh
case "$1" in
claim-batch) cat claim-reply; exit 2;;
release) test -e release-reply || exit 2; cat release-reply;;
show) printf '%s' '{"key":"demo:ONE","epoch":17,"state":"open"}';;
heartbeat-batch) printf '%s' '{"results":[{"key":"demo:ONE","error":"bad_state"}]}'; exit 2;;
*) exit 99;;
esac
"#,
    );
    let module = module_path!().split_once("::").unwrap().1;
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("{module}::{test}"), "--nocapture"])
        .env(ROOT, path)
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", path.join("token"))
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

/// Confirm a refused legacy partial grant only when live Keeper shows it has ended.
#[test]
fn refused_legacy_release_checks_the_live_epoch() {
    let Some(services) = live_keeper("refused_legacy_release_checks_the_live_epoch") else {
        return;
    };
    let deadline = Instant::now() + Duration::from_secs(45);
    fs::write(
        services.repo_dir.join("claim-reply"),
        json!({"results":[{"key":"demo:ONE","epoch":17,"lease_until":LEASE},
            {"key":"demo:TWO","error":"denied"}]})
        .to_string(),
    )
    .unwrap();
    let answer = services
        .request_claim(
            &["demo:ONE".into(), "demo:TWO".into()],
            &Services::new_claim_request(false),
            Some(deadline),
        )
        .unwrap();
    assert!(matches!(answer.refusal, Some(ClaimRefusal::Denied(_))));
    let [grant] = answer.grants.as_slice() else {
        panic!("expected exactly one acknowledged grant");
    };
    assert!(!grant.run_bound);
    assert_eq!(grant.epoch, 17);
    let release = |epoch| {
        fs::write(
            services.repo_dir.join("live-item"),
            json!({"key":grant.key,"epoch":epoch,"state":"claimed"}).to_string(),
        )
        .unwrap();
        services.release(grant, Some(deadline))
    };
    assert_eq!(
        release(17).unwrap_err(),
        "claim release could not be confirmed"
    );
    release(18).unwrap();
    for state in ["parked", "waiting", "failed", "needs_input"] {
        fs::write(
            services.repo_dir.join("live-item"),
            json!({"key":grant.key,"epoch":17,"state":state,"claimed_by":null}).to_string(),
        )
        .unwrap();
        services.release(grant, Some(deadline)).unwrap();
    }
    for (reply, confirmed) in [
        (json!({}), false),
        (json!({"key":"demo:TWO"}), false),
        (json!({"key":"demo:ONE"}), true),
    ] {
        fs::write(services.repo_dir.join("release-reply"), reply.to_string()).unwrap();
        assert_eq!(release(17).is_ok(), confirmed, "{reply}");
    }
    fs::write(services.repo_dir.join("release-reply"), "{}").unwrap();
    release(18).unwrap();
    fs::write(services.repo_dir.join("verified"), "").unwrap();
}

/// Use current Keeper evidence to settle a failed return.
#[test]
fn refused_release_requires_a_live_current_epoch() {
    let Some(services) = live_keeper("refused_release_requires_a_live_current_epoch") else {
        return;
    };
    let grant = Grant {
        key: "demo:ONE".into(),
        epoch: 17,
        run_bound: true,
    };
    let deadline = Instant::now() + Duration::from_secs(45);
    assert!(services.release(&grant, Some(deadline)).is_err(), "offline");
    for (epoch, state, run, settled) in [
        (16, "open", None, false),
        (17, "in_review", Some("run-fixture"), false),
        (17, "open", None, true),
        (18, "claimed", Some("run-other"), true),
    ] {
        fs::write(
            services.repo_dir.join("live-item"),
            json!({"key":grant.key,"epoch":epoch,"state":state,"claim_run_id":run}).to_string(),
        )
        .unwrap();
        assert_eq!(
            services.release(&grant, Some(deadline)).is_ok(),
            settled,
            "{epoch} {state}"
        );
    }
    fs::write(services.repo_dir.join("verified"), "").unwrap();
}

/// A bad-state heartbeat retains the same run in review and ends a replaced binding.
#[test]
fn batch_renewal_checks_the_live_run_in_review() {
    let Some(services) = live_keeper("batch_renewal_checks_the_live_run_in_review") else {
        return;
    };
    let items = ["demo:ONE".to_owned()];
    let grants = [Grant {
        key: items[0].clone(),
        epoch: 17,
        run_bound: true,
    }];
    for (epoch, run, expected) in [
        (17, Some("run-fixture"), Ok((0, 1))),
        (17, Some("run-other"), Ok((0, 0))),
        (18, Some("run-fixture"), Ok((0, 0))),
        (16, Some("run-fixture"), Err(())),
        (17, None, Err(())),
    ] {
        fs::write(
            services.repo_dir.join("live-item"),
            json!({"key":items[0],"epoch":epoch,"state":"in_review","claim_run_id":run})
                .to_string(),
        )
        .unwrap();
        let result = services
            .renewed_grants(&items, &grants)
            .map(|(live, in_review)| (live.len(), in_review))
            .map_err(|_| ());
        assert_eq!(result, expected, "{epoch} {run:?}");
    }
    fs::write(services.repo_dir.join("verified"), "").unwrap();
}

#[test]
fn a_saved_held_claim_is_renewed_through_the_keeper_heartbeat() {
    let dir = tempfile::tempdir().unwrap();
    let services = fixture(dir.path());
    write_private_executable(dir.path().join("pg"), format!(
        "#!/bin/sh\n         test -z \"$PG_CLAIM_RUN_ID\" || exit 91\n         case \"$1\" in\n         heartbeat-batch) printf '%s\\n' '{{\"results\":[{{\"key\":\"demo:ONE\",\"epoch\":17,\"lease_until\":\"{LEASE}\"}}]}}';;\n         release) printf '%s\\n' '{{\"key\":\"demo:ONE\"}}';;\n         *) exit 99;;\n         esac\n",
    ));
    let grants = vec![Grant {
        key: "demo:ONE".into(),
        epoch: 17,
        run_bound: false,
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
    services.release(&grants[0], None).unwrap();
}
