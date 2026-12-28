//! Exercise saved checkpoint compatibility and replay.
use super::{real_batch_steps_command, Fixture, BASE, ITEMS};
use serde_json::json;
use std::{fs, path::Path, process::Command};

/// A direct refusal finalizes the saved run and preserves the caller's matching grants.
#[test]
fn closing_round_refuses_old_supplied_batch_epochs_and_preserves_the_saved_grants() {
    use pg_worker_core::{executable_test_support::write_private_executable, run::chain_record};

    const REASON: &str = "batch-steps cannot resume with caller-supplied claim epochs";
    let fixture = Fixture::new();
    let root = fixture.root();
    let (mut command, mut request) = standalone_resume(&fixture);
    command.args(["--item", ITEMS[1]]);
    let epochs = json!({"demo:ONE":7,"demo:TWO":8});
    request["card"]["item_keys"] = json!(ITEMS);
    request["card"]["claim_epochs"] = epochs.clone();
    request["card"]["admission_run_id"] = json!("run-fixture");
    fs::write(fixture.request(), request.to_string()).unwrap();

    let receipt: chain_record::Receipt<chain_record::Admission> = serde_json::from_value(json!({
        "schema":1, "batch_id":"run-fixture", "writer_run_id":"run-fixture", "repository":"demo/repo",
        "time":chrono::Utc::now(), "attempt":1, "state":"admitted", "epochs":epochs,
        "items":[{"key":"demo:ONE","revision":"r1"},{"key":"demo:TWO","revision":"r2"}],
        "launch_claimed":[], "claimant":"fixture-claimant", "computer":"fixture",
        "branch":request["card"]["push_ref"], "base_commit":request["card"]["batch_steps"]["base"],
    })).unwrap();
    chain_record::write(root, &receipt).unwrap();
    write_private_executable(
        root.join("bin/pg"),
        "#!/bin/sh\ntest \"$1\" = release || exit 99\nprintf '%s %s\\n' \"$3\" \"$PG_EPOCH\" >> released\nprintf '{}'",
    );
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(REASON),
        "{output:?}"
    );
    assert!(!root.join("repo/released").exists());
    let saved = chain_record::read::<chain_record::Admission>(root, "run-fixture")
        .unwrap()
        .unwrap();
    assert_eq!(saved, receipt);
    let record_path = fixture.request().with_file_name("record.json");
    let record = fs::read(&record_path).unwrap();
    let row: serde_json::Value = serde_json::from_slice(&record).unwrap();
    assert_eq!(row["status"], "failed", "{row}");
    assert_eq!(row["exit_code"], 2, "{row}");
    assert_eq!(row["reason"], REASON, "{row}");
    assert_eq!(row["error"], REASON, "{row}");
    assert!(row["ended"].is_number(), "{row}");
    assert!(!root.join("worktree").exists());
    assert!(!fixture.steps().exists());

    let replay = command.output().unwrap();
    assert_eq!(replay.status.code(), Some(2), "{replay:?}");
    assert!(String::from_utf8_lossy(&replay.stderr).contains(REASON));
    assert_eq!(fs::read(&record_path).unwrap(), record);
    assert!(!root.join("repo/released").exists());
}

#[test]
fn standalone_resume_with_only_a_record_path_refuses_before_keeper() {
    use pg_worker_core::executable_test_support::write_private_executable;

    let fixture = Fixture::new();
    let (mut command, mut request) = standalone_resume(&fixture);
    request["batch_claims"] = json!([{"key":"demo:ONE","epoch":99}]);
    fs::write(fixture.request(), request.to_string()).unwrap();
    write_private_executable(
        fixture.root().join("bin/pg"),
        "#!/bin/sh\ntouch keeper-requested\nexit 99\n",
    );
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("saved batch checkpoint missing"),
        "{output:?}"
    );
    assert!(!fixture.root().join("repo/keeper-requested").exists());
    assert!(!fixture.steps().exists());
}

/// A verified steps file cannot replace the missing grant receipt.
#[test]
fn standalone_checkpoint_without_its_claim_refuses_before_keeper() {
    use pg_worker_core::executable_test_support::write_private_executable;

    let fixture = Fixture::new();
    let (mut command, _) = standalone_resume(&fixture);
    save_checkpoint(&fixture, 2, true);
    fs::remove_file(fixture.request().with_file_name("batch-steps-claim.json")).unwrap();
    write_private_executable(
        fixture.root().join("bin/pg"),
        "#!/bin/sh\ntouch keeper-requested\nexit 99\n",
    );
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("saved batch claim unavailable"),
        "{output:?}"
    );
    assert!(!fixture.root().join("repo/keeper-requested").exists());
}

/// A bound version 1 resume keeps writer work and asks again only for unbound acceptance.
#[test]
fn version_one_resumes_after_checks_and_repeats_only_the_acceptance() {
    for mode in ["after-checks", "after-accept"] {
        let fixture = Fixture::new();
        fixture.interrupt(mode);
        let calls = fixture.calls();
        let mut saved: serde_json::Value =
            serde_json::from_slice(&fs::read(fixture.steps()).unwrap()).unwrap();
        saved["version"] = json!(1);
        // A retired suffix need not be understood in order to resume the checked head.
        if mode == "after-accept" {
            saved["rows"].as_array_mut().unwrap().push(json!({
                "step": {"type":"train_join"}, "stage": {}
            }));
        }
        bind_steps(&fixture, &saved);
        let receipt = fixture.run("accept");
        assert_eq!(receipt.json()["outcome"], "queued");
        let expected = if mode == "after-checks" {
            &[
                "review",
                "fix",
                "fast_checks",
                "review",
                "push",
                "ci_class",
                "handover",
            ][..]
        } else {
            &["review", "push", "ci_class", "handover"][..]
        };
        assert_eq!(&fixture.calls()[calls.len()..], expected);
        let resumed = fixture.rows();
        let retained = if mode == "after-checks" { 4 } else { 7 };
        assert_eq!(
            &resumed[..retained],
            &saved["rows"].as_array().unwrap()[..retained]
        );
    }
}

/// Foreign, damaged, unbound and unreadable-prefix checkpoints leave all grants alone.
#[test]
fn an_untrusted_version_one_checkpoint_refuses_without_releasing_claims() {
    use pg_worker_core::executable_test_support::write_private_executable;

    for (fault, reason) in [
        ("foreign", "saved batch inputs differ"),
        ("damaged", "steps file digest differs"),
        ("unbound", "unbound steps file or intent"),
        ("prefix", "version 1 checkpoint prefix"),
    ] {
        let fixture = Fixture::new();
        let (mut command, _) = standalone_resume(&fixture);
        save_checkpoint(&fixture, 1, true);
        let root = fixture.root();
        let binding_path = fixture.steps().with_file_name("batch-steps-inputs.json");
        let claim_path = fixture.steps().with_file_name("batch-steps-claim.json");
        let original_claim = fs::read(&claim_path).unwrap();
        match fault {
            "foreign" => {
                let mut binding: serde_json::Value =
                    serde_json::from_slice(&fs::read(&binding_path).unwrap()).unwrap();
                binding["run_id"] = json!("run-other");
                fs::write(binding_path, binding.to_string()).unwrap();
            }
            "damaged" => {
                let mut bytes = fs::read(fixture.steps()).unwrap();
                bytes.push(b' ');
                fs::write(fixture.steps(), bytes).unwrap();
            }
            "unbound" => fs::remove_file(binding_path).unwrap(),
            "prefix" => {
                let mut steps: serde_json::Value =
                    serde_json::from_slice(&fs::read(fixture.steps()).unwrap()).unwrap();
                steps["rows"][0]["step"]["type"] = json!("unknown");
                bind_steps(&fixture, &steps);
            }
            _ => unreachable!(),
        }
        write_private_executable(
            root.join("bin/pg"),
            "#!/bin/sh\ntouch keeper-requested\nexit 99\n",
        );
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{fault}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{fault}: {output:?}"
        );
        assert!(!root.join("repo/keeper-requested").exists());
        assert_eq!(fs::read(claim_path).unwrap(), original_claim);
    }
}

/// Publish fixture bytes with the matching checkpoint digest.
fn bind_steps(fixture: &Fixture, steps: &serde_json::Value) {
    use sha2::{Digest, Sha256};
    let path = fixture.steps().with_file_name("batch-steps-inputs.json");
    let mut binding: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let bytes = serde_json::to_vec(steps).unwrap();
    binding["steps_sha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
    fs::write(fixture.steps(), bytes).unwrap();
    fs::write(path, binding.to_string()).unwrap();
}

/// A checkpoint at the claim boundary ignores obsolete input and uses the saved epoch.
#[test]
fn closing_round_standalone_resume_ignores_obsolete_batch_claims_input() {
    use pg_worker_core::executable_test_support::write_private_executable;

    let fixture = Fixture::new();
    let (mut command, mut request) = standalone_resume(&fixture);
    request["batch_claims"] = json!([{"key":"demo:ONE","epoch":99}]);
    fs::write(fixture.request(), request.to_string()).unwrap();
    save_checkpoint(&fixture, 2, false);
    write_private_executable(
        fixture.root().join("bin/pg"),
        r#"#!/bin/sh
case "$1" in
    heartbeat-batch)
        test "$2 $3 $4 $5" = '--json --claim demo:ONE 7' || exit 99
        touch claim-requested
        printf '%s' '{"results":[{"key":"demo:ONE","error":"epoch_stale"}]}'
        exit 2;;
    release)
        test "$3 $PG_EPOCH" = 'demo:ONE 7' || exit 99
        touch saved-epoch-returned
        printf '{}';;
    *) exit 99;;
esac
"#,
    );
    let output = command.output().unwrap();
    let receipt: serde_json::Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
    assert_eq!(receipt["outcome"], "failed", "{receipt}");
    assert_eq!(receipt["step"], "claim", "{receipt}");
    assert!(fixture.root().join("repo/claim-requested").exists());
    assert!(fixture.root().join("repo/saved-epoch-returned").exists());
}

/// A crash after saving the epoch can recover the claim row without claiming again.
#[test]
fn standalone_resume_replays_a_saved_claim_without_a_claim_row() {
    use pg_worker_core::executable_test_support::write_private_executable;

    let fixture = Fixture::new();
    let (mut command, _) = standalone_resume(&fixture);
    save_checkpoint(&fixture, 2, false);
    write_private_executable(
        fixture.root().join("bin/pg"),
        r#"#!/bin/sh
test "$1 $2 $3 $4 $5" = 'heartbeat-batch --json --claim demo:ONE 7' || exit 99
if test -e saved-epoch-renewed; then
    printf '%s' '{"results":[{"key":"demo:ONE","error":"epoch_stale"}]}'
    exit 2
fi
touch saved-epoch-renewed
printf '%s' '{"results":[{"key":"demo:ONE","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}]}'
"#,
    );
    let output = command.output().unwrap();
    let receipt: serde_json::Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
    assert_eq!(receipt["step"], "worktree", "{receipt}");
    let rows = fixture.rows();
    assert_eq!(rows[0]["step"]["type"], "claim");
    assert_eq!(rows[0]["step"]["result"]["status"], "completed");
    assert!(fixture.root().join("repo/saved-epoch-renewed").exists());
}

/// A bound version 2 file must contain supported steps and satisfy the strict schema.
#[test]
fn standalone_checkpoint_refuses_retired_steps_and_duplicate_fields() {
    use sha2::{Digest, Sha256};

    for (bytes_prefix, reason) in [
        (r#"{"version":2,"#, "duplicate field `version`"),
        ("", "unknown variant `train_join`"),
    ] {
        let fixture = Fixture::new();
        let (mut command, _) = standalone_resume(&fixture);
        save_checkpoint(&fixture, 2, true);
        let steps = fixture.steps();
        let mut saved = pg_spawnd::record_file::read_json(&steps).unwrap();
        if bytes_prefix.is_empty() {
            saved["rows"][0]["step"]["type"] = json!("train_join");
        }
        let mut bytes = saved.to_string();
        if !bytes_prefix.is_empty() {
            bytes.replace_range(..1, bytes_prefix);
        }
        fs::write(steps, &bytes).unwrap();
        let inputs = fixture.request().with_file_name("batch-steps-inputs.json");
        let mut binding = pg_spawnd::record_file::read_json(&inputs).unwrap();
        binding["steps_sha256"] = json!(format!("{:x}", Sha256::digest(bytes.as_bytes())));
        fs::write(inputs, binding.to_string()).unwrap();

        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{output:?}"
        );
        assert!(!fixture.root().join("repo/fixture-keeper-calls").exists());
    }
}

/// Save a bound checkpoint and epoch at either side of the claim-row write.
fn save_checkpoint(fixture: &Fixture, version: u32, claim_row: bool) {
    use sha2::{Digest, Sha256};

    let root = fixture.root();
    let request = fixture.request();
    let steps = fixture.steps();
    let brief = fixture.brief();
    let path = |name| request.with_file_name(name);
    let saved_request = fs::read(&request).unwrap();
    let card: serde_json::Value = serde_json::from_slice(&saved_request).unwrap();
    let base = &card["card"]["batch_steps"]["base"];
    let sha = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
    let grants = json!([{"key":ITEMS[0],"epoch":7}]);
    let claim = sha(grants.to_string().as_bytes());
    let rows = claim_row.then(|| json!({
        "step":{"type":"claim","items":[ITEMS[0]],"result":{"status":"completed","output":{"claim":claim}}},
        "stage":{"step_index":0,"attempt":1,"started_at_ms":1,"ended_at_ms":2}
    })).into_iter().collect::<Vec<_>>();
    let saved =
        json!({"version":version,"repo":"demo/repo","batch_key":"batch-1","rows":rows}).to_string();
    fs::write(&steps, &saved).unwrap();
    fs::write(
        path("batch-steps-inputs.json"),
        json!({
            "files":{"repo":root.join("repo"),"request":request,"steps":steps,"brief":brief,
                "request_sha256":sha(&saved_request),"brief_sha256":sha(&fs::read(&brief).unwrap())},
            "batch_key":"batch-1","repo_slug":"demo/repo","origin":"https://example.invalid/demo/repo.git",
            "run_id":"run-fixture","host":"fixture","lane":"refs/heads/lane/fixture",
            "items":[ITEMS[0]],"base":base,"worktree":root.join("worktree"),
            "steps_sha256":sha(saved.as_bytes())
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        path("batch-steps-claim.json"),
        json!({"status":"held","grants":grants}).to_string(),
    )
    .unwrap();
}

pub(super) fn standalone_resume(fixture: &Fixture) -> (Command, serde_json::Value) {
    let mut command = real_batch_steps_command(fixture);
    let mount = fixture.root().join("build-mount");
    fs::create_dir(&mount).unwrap();
    command
        .env("PLANGRAPH_BUILD_MOUNTS", &mount)
        .env("PG_TEST_BUILD_MOUNT", &mount);
    let request_path = fixture.request();
    let request: serde_json::Value =
        serde_json::from_slice(&fs::read(&request_path).unwrap()).unwrap();
    let mut record = request["record"].clone();
    record["batch_steps_file"] = json!(fixture.steps());
    record["cargo_build"] = request["cargo_build"].clone();
    record["cwd"] = json!(fixture.root().join("worktree"));
    fs::write(
        request_path.with_file_name("record.json"),
        record.to_string(),
    )
    .unwrap();
    (command, request)
}

#[test]
fn killed_batch_steps_resumes_with_original_session() {
    let fixture = Fixture::new();
    fixture.interrupt("after-review");
    let saved = fs::read(fixture.steps()).unwrap();
    let prefix = fixture.rows();
    let calls = fixture.calls();
    assert_eq!(
        calls,
        ["claim", "worktree", "write", "fast_checks", "review"]
    );
    // Simulate a death after the review row was published but before its intent was cleared.
    fixture.intent(json!({"step":"review","step_index":4,"attempt":1}));
    let finished = fixture.run("accept");
    assert_eq!(finished.stdout.lines().next(), Some("fixture launch began"));
    assert_eq!(finished.stdout.lines().last(), Some("fixture launch ended"));
    let expected = json!({"batch_key":"batch-1", "steps":fixture.steps(),
        "outcome":"queued", "head":format!("{:040x}", 2), "pr":7});
    finished.receipt(0, expected.clone());
    assert_eq!(&fixture.rows()[..prefix.len()], prefix);
    let resumed = fs::read(fixture.steps()).unwrap();
    let saved_rows = saved.strip_suffix(b"\n  ]\n}").unwrap();
    assert_eq!(
        resumed.strip_prefix(saved_rows).unwrap().first(),
        Some(&b',')
    );
    assert_eq!(
        &fixture.calls()[calls.len()..],
        [
            "fix",
            "fast_checks",
            "review",
            "push",
            "ci_class",
            "handover"
        ]
    );
    let joined = fixture.rows();
    fixture.run("accept").receipt(0, expected);
    assert_eq!(fixture.rows(), joined);
    assert_eq!(fixture.calls().len(), 11);
}

#[test]
/// The dispatcher clears a wait intent and reuses the saved head in a fresh process.
fn batch_steps_waits_then_reviews_once_without_another_write() {
    let fixture = Fixture::new();
    let waiting = fixture.run("no-seat");
    assert_eq!(waiting.code, Some(0));
    assert_eq!(waiting.json()["outcome"], "waiting");
    let head = waiting.json()["head"].clone();
    assert_eq!(fixture.rows().len(), 4);
    assert!(!fixture
        .steps()
        .with_file_name("batch-steps-intent.json")
        .exists());

    let resumed = fixture.run("accept");
    assert_eq!(resumed.code, Some(0));
    assert_eq!(resumed.json()["outcome"], "queued");
    assert_eq!(fixture.rows()[4]["step"]["head"], head);
    assert_eq!(fixture.rows()[4]["stage"]["attempt"], 1);
    assert_eq!(
        fixture.calls(),
        [
            "claim",
            "worktree",
            "write",
            "fast_checks",
            "wait-for-seat",
            "review",
            "push",
            "ci_class",
            "handover",
        ]
    );
}

#[test]
fn batch_steps_refuses_mismatched_or_uncertain_resume() {
    let fixture = Fixture::new();
    fixture.interrupt("after-review");
    let rows = fixture.rows();
    let calls = fixture.calls();
    let mut wrong_base = fixture.args();
    let base = wrong_base.iter_mut().find(|arg| *arg == BASE).unwrap();
    *base = "f".repeat(40);
    fixture.run_args("accept", &wrong_base).refusal("base");
    let mut wrong_request = fixture.args();
    let request = wrong_request
        .iter_mut()
        .find(|arg| Path::new(arg.as_str()) == fixture.request())
        .unwrap();
    *request = fixture
        .root()
        .join("other/native-request.json")
        .to_str()
        .unwrap()
        .into();
    fixture
        .run_args("accept", &wrong_request)
        .refusal("request");
    fs::write(fixture.brief(), "edited\n").unwrap();
    fixture.run("accept").refusal("brief");
    fs::write(fixture.brief(), "fixture prompt\n").unwrap();
    fixture.intent(json!({"step":"fix","step_index":5,"attempt":1}));
    fixture.run("accept").refusal("uncertain");
    assert_eq!(fixture.rows(), rows);
    assert_eq!(fixture.calls(), calls);
    assert!(fixture.root().join("calls").is_file());
}
