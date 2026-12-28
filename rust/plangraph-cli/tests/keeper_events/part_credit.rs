//! Exercise the part-credit command's local validation and dry-run boundary.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, process::Command};

#[cfg(unix)]
#[path = "part_credit_fixture.rs"]
mod fixture;

/// Build the reviewed request wire with stable per-family identities.
fn request(head: &str, key: &str) -> Value {
    let families: Vec<_> = [("anthropic", "run-first"), ("muse", "run-second")]
        .into_iter()
        .map(|(family, run)| {
            let mut hash = Sha256::new();
            for field in [key, "2", "3", head, family] {
                hash.update((field.len() as u64).to_be_bytes());
                hash.update(field.as_bytes());
            }
            json!({"family":family,"verdict":"PASS","findings":[],
                   "findings_digest":format!("{:x}", Sha256::digest(b"[]")),
                   "delivery_id":format!("{:x}", hash.finalize()),"source_run_ids":[run],
                   "source_proofs":[{"run_id":run,"attempt_id":1,
                       "record_digest":"c".repeat(64),"delivery_digest":"d".repeat(64)}]})
        })
        .collect();
    json!({"version":1,"key":key,"epoch":2,"round":3,"head":head,
        "manifest_digest":"e".repeat(64),"roster_digest":"f".repeat(64),
        "membership_digest":"a".repeat(64),"families":families})
}

/// Validate the exact wire in dry-run mode without opening a credential or outbox.
#[test]
fn part_credit_dry_run_validates_delivery_ids_without_writes() {
    let fixture = tempfile::tempdir().unwrap();
    let bundle = fixture.path().join("requests.json");
    let outbox = fixture.path().join("outbox");
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args([
                "keeper-outbox",
                "part-credit",
                "https://fixture.invalid",
                "--dry-run",
            ])
            .arg(fixture.path())
            .env("PLANGRAPH_ENV_FILE", fixture.path().join("no-env"))
            .env("PG_OUTBOX", &outbox)
            .env("PG_TOKEN_FILE", fixture.path().join("unavailable"))
            .output()
            .unwrap()
    };
    let valid = request(&"b".repeat(40), "demo:REVIEW");
    fs::write(&bundle, json!([valid]).to_string()).unwrap();
    let completed = run();
    assert!(
        completed.status.success(),
        "{}",
        String::from_utf8_lossy(&completed.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&completed.stdout).unwrap()["requests"],
        1
    );
    let mut invalid = valid;
    invalid["families"][1]["delivery_id"] = json!("0".repeat(64));
    fs::write(&bundle, json!([invalid]).to_string()).unwrap();
    assert!(!run().status.success());
    assert!(!fixture.path().join("outbox.d").exists());
    assert!(!outbox.exists());
    assert_eq!(fs::read_dir(fixture.path()).unwrap().count(), 1);
}

/// The ordinary command reaches Keeper transport with its existing file reader.
#[test]
fn part_context_reads_the_ordinary_login_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ordinary-login");
    fs::write(&path, "fixture-login").unwrap();
    #[cfg(unix)]
    let path = {
        use std::os::unix::fs::{symlink, PermissionsExt};
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let link = root.path().join("login-link");
        symlink(path, &link).unwrap();
        link
    };
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args([
            "keeper-outbox",
            "part-credit-context",
            "invalid-url",
            "demo:REVIEW",
        ])
        .env("PLANGRAPH_ENV_FILE", root.path().join("no-env"))
        .env("PG_TOKEN_FILE", path)
        .env_remove("PG_PART_REVIEW_DISPATCHER_FILE_ID")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(4));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "keeper outbox: keeper transport did not return a receipt\n"
    );
}

/// The outbox checks the current descriptor even after the supervisor approved the path.
#[cfg(unix)]
#[test]
fn part_dispatcher_rejects_changed_file() {
    use pg_worker_core::run::record_io::atomic_write_private;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("identity");
    atomic_write_private(&path, b"fixture-identity").unwrap();
    let approved = fs::File::open(&path).unwrap();
    let metadata = approved.metadata().unwrap();
    let identity = format!("{}:{}", metadata.dev(), metadata.ino());
    let run = |message| {
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args([
                "keeper-outbox",
                "part-credit-context",
                "invalid-url",
                "demo:REVIEW",
            ])
            .env("PLANGRAPH_ENV_FILE", root.path().join("no-env"))
            .env("PG_TOKEN_FILE", &path)
            .env("PG_PART_REVIEW_DISPATCHER_FILE_ID", &identity)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(4));
        assert!(output.stdout.is_empty());
        assert_eq!(String::from_utf8_lossy(&output.stderr), message);
    };
    run("keeper outbox: keeper transport did not return a receipt\n");

    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    run("keeper outbox: invalid part review dispatcher credential\n");

    atomic_write_private(&path, b"other-fixture-identity").unwrap();
    run("keeper outbox: invalid part review dispatcher credential\n");
}

/// A negative closes the decision window once, despite a concurrent replay or lost acknowledgement.
#[cfg(unix)]
#[test]
fn part_credit_replay_is_atomic_and_bound_to_original_evidence() {
    let mut keeper = fixture::Keeper::start();
    let mut request = request(&keeper.head, "demo:REVIEW");
    request["families"][0]["verdict"] = json!("REQUEST_CHANGES");
    // The typed wire orders these fields in its canonical finding encoding.
    let finding =
        br#"[{"severity":"HIGH","path":"sample.rs","line":1,"description":"Fixture dissent"}]"#;
    request["families"][0]["findings"] = serde_json::from_slice(finding).unwrap();
    request["families"][0]["findings_digest"] = json!(format!("{:x}", Sha256::digest(finding)));
    assert_eq!(
        keeper.post(
            "part_review_context",
            &keeper.dispatcher,
            &json!({"key":"demo:REVIEW"})
        ),
        (
            200,
            json!({"key":"demo:REVIEW","epoch":2,"round":3,"head":keeper.head})
        )
    );
    let bundle = keeper.bundle(&mut request, "first");
    let proof = keeper.protect(&request);
    assert_eq!(
        keeper
            .post("part_review_reconcile", &keeper.router, &request)
            .0,
        403
    );
    let mut unrelated = request.clone();
    unrelated["families"][0]["family"] = json!("invalid");
    assert_eq!(
        keeper
            .post("part_review_reconcile", &keeper.dispatcher, &unrelated)
            .0,
        400
    );
    assert_eq!(
        keeper
            .post(
                "part_review_context",
                &keeper.dispatcher,
                &json!({"key":"demo:MISSING"})
            )
            .0,
        404
    );
    for key in [json!({"item":"demo:REVIEW"}), json!(["demo:REVIEW"])] {
        let mut malformed = request.clone();
        malformed["key"] = key;
        let (status, reply) = keeper.post("part_review_reconcile", &keeper.dispatcher, &malformed);
        assert_eq!(status, 400, "{reply}");
        assert_eq!(reply["error"], "validation");
    }
    let mut stale = request.clone();
    stale["round"] = json!(4);
    for family in stale["families"].as_array_mut().unwrap() {
        family["delivery_id"] = json!(pg_worker_core::review_split::part_delivery_id(
            "demo:REVIEW",
            2,
            4,
            &keeper.head,
            family["family"].as_str().unwrap()
        ));
    }
    let _stale_bundle = keeper.bundle(&mut stale, "stale");
    keeper.protect(&stale);
    assert_eq!(
        keeper
            .post("part_review_reconcile", &keeper.dispatcher, &stale)
            .0,
        409
    );

    keeper.lose_acknowledgement(&request);
    let committed = keeper
        .db
        .query_one(
            "SELECT count(*) FROM events WHERE key='demo:REVIEW' AND type='changes_requested'",
            &[],
        )
        .unwrap();
    assert_eq!(
        committed.get::<_, i64>(0),
        1,
        "commit predates client replay"
    );
    let outcome = keeper.deliver(&bundle);
    assert_eq!(outcome["result"], "ok", "{outcome}");
    let receipt = outcome["reply"].clone();
    assert_eq!(keeper.deliver(&bundle), outcome);

    assert!(receipt["head_acceptance"].is_null());
    assert_eq!(
        receipt["families"][0]["source_run_ids"],
        json!(["run-first"])
    );
    fs::remove_file(proof).unwrap();
    std::thread::scope(|scope| {
        let address = keeper.address;
        let dispatcher = &keeper.dispatcher;
        let request = &request;
        let retries: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(move || {
                    fixture::post(address, "part_review_reconcile", dispatcher, request)
                })
            })
            .collect();
        for retry in retries {
            assert_eq!(retry.join().unwrap(), (200, receipt.clone()));
        }
    });
    let mut conflict = request.clone();
    let second = keeper.bundle(&mut conflict, "second");
    assert_ne!(bundle, second);
    fs::remove_file(second.join("compact.json")).unwrap();
    let interrupted = keeper.deliver_output(&second);
    assert!(!interrupted.status.success() && interrupted.stdout.is_empty());
    assert!(second.join("full.json").is_file());
    assert_eq!(keeper.deliver(&bundle), outcome);
    assert_eq!(
        keeper
            .post("part_review_reconcile", &keeper.dispatcher, &conflict)
            .0,
        409
    );
    let row = keeper.db.query_one(
        "SELECT state,(SELECT count(*) FROM events WHERE key='demo:REVIEW' AND type='changes_requested')
         FROM items WHERE key='demo:REVIEW'", &[],
    ).unwrap();
    assert_eq!(row.get::<_, String>(0), "claimed");
    assert_eq!(row.get::<_, i64>(1), 1);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let (status, projection) = keeper.post(
        "part_review_receipts",
        &keeper.router,
        &json!({"project":"demo","since":now.saturating_sub(600),"until":now+60}),
    );
    assert_eq!(status, 200);
    assert_eq!(projection["window"]["records"][0]["receipt"], receipt);
    let (_, empty) = keeper.post(
        "part_review_receipts",
        &keeper.router,
        &json!({"project":"demo","since":1,"until":2}),
    );
    assert_eq!(
        empty["window"]["source_revision"],
        projection["window"]["source_revision"]
    );
    assert_eq!(empty["window"]["record_count"], 0);
}

/// Exercise the routed split result through Keeper and an outbox restart.
#[cfg(unix)]
#[test]
fn part_credit_records_routed_result_on_its_keeper_item() {
    routed::records_two_scoped_decisions();
}

#[cfg(unix)]
#[path = "part_credit_fixture_route.rs"]
mod routed;
