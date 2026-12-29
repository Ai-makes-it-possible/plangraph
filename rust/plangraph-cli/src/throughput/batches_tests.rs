use super::*;
use serde_json::{json, Value};
use std::fs;

const RUN: &str = "run-first";
const REPO: &str = "example/sample";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MERGE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const NEXT_HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";
const NEXT_MERGE: &str = "dddddddddddddddddddddddddddddddddddddddd";
const AT: &str = "2026-12-26T10:00:00Z";

/// Build the common header read by the production receipt validator.
fn receipt(run: &str, state: &str, attempt: u64, detail: Value) -> Value {
    let mut value = json!({
        "schema":1, "batch_id":"batch-sample", "writer_run_id":run, "repository":REPO,
        "items":[{"key":"sample:BUILD","revision":"r1"}],"time":AT,"state":state,"attempt":attempt,
    });
    value
        .as_object_mut()
        .unwrap()
        .extend(detail.as_object().unwrap().clone());
    value
}

/// Persist evidence through the canonical typed writer.
fn save<T: Step>(root: &Path, value: Value) {
    chain_record::write(root, &serde_json::from_value::<Receipt<T>>(value).unwrap()).unwrap();
}

/// Put an ordinary local run record beside its receipt directory.
fn local_run(root: &Path, run: &str) {
    let dir = root.join("runs").join(run);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("record.json"),
        json!({"run_id":run,"host":"fixture-local","started":200}).to_string(),
    )
    .unwrap();
}

/// Pick the attempt selected from the fixture's persisted run sources.
fn selected(root: &Path) -> Box<Attempt> {
    let mut result = projection(root);
    let Selection::Selected(attempt) = result.batches.remove("batch-sample").unwrap() else {
        panic!("expected one verified writer attempt");
    };
    attempt
}

/// Read both local and daemon-owned sources using the real projection entry point.
fn projection(root: &Path) -> Projection {
    let goals = BTreeSet::from(["goal".to_owned()]);
    let acceptance = |_: &Common, entry: &Activation| {
        (entry.computer == "fixture-install"
            && entry.activation == "activation"
            && entry.acceptance_digest == "digest")
            .then_some(&goals)
    };
    project(
        root,
        "fixture-local",
        "fixture-local",
        &Default::default(),
        REPO,
        &InstallEvidence {
            checkout: root,
            acceptance: &acceptance,
        },
    )
}

/// Seed consecutive exact write and queue receipts without modifying downstream files.
fn merge(root: &Path, attempt: u64, head: &str, commit: &str) {
    save::<Write>(
        root,
        receipt(
            RUN,
            "checked",
            attempt,
            json!({
                "head":head, "basis":HEAD, "gates":[], "check_stamp":"checked", "saved_step":"tested",
            }),
        ),
    );
    save::<LandingQueue>(root, receipt(RUN, "merged", attempt, landing(head, commit)));
}

/// Represent a complete merge using the controller and writer's common landing fields.
fn landing(head: &str, commit: &str) -> Value {
    json!({
        "number":7, "reviewed_head":head, "merge_run_id":"run-merge",
        "merge_commit":commit, "merge_time":AT,"since":AT,"reason":"merge recorded",
    })
}

/// Build an activation with separately controlled proof and answers.
fn install_receipt(
    attempt: u64,
    revision: &str,
    activation: &str,
    digest: &str,
    answers: Value,
) -> Value {
    receipt(
        RUN,
        "installed",
        attempt,
        json!({"entries":[{
            "computer":"fixture-install","contains_merge_commit":true,"activation":activation,
            "revision":revision,"acceptance_digest":digest,"answers":answers,
            "watch_start":AT,"watch_end":AT
        }]}),
    )
}

/// Both downstream files on disk must prove the selected merge even after a newer head lands.
#[test]
fn a_second_merge_cannot_inherit_the_first_install_or_close() {
    let root = tempfile::tempdir().unwrap();
    local_run(root.path(), RUN);
    merge(root.path(), 1, HEAD, MERGE);
    save::<Install>(
        root.path(),
        install_receipt(1, MERGE, "activation", "digest", json!({"goal":"passed"})),
    );
    save::<Outcome>(
        root.path(),
        receipt(
            RUN,
            "done",
            1,
            json!({
                "missing_goals":[],
                "proofs":{"goal":{"line":"Goal passed","reference":format!("https://github.com/{REPO}/commit/{MERGE}")}}
            }),
        ),
    );
    save::<Pick>(
        root.path(),
        receipt(
            RUN,
            "picked",
            1,
            json!({
                "wish":"sample:WISH","card_digest":"card","brief_digest":"brief",
                "created":AT,"expires":AT,"start_given_by":"fixture"
            }),
        ),
    );
    save::<Admission>(
        root.path(),
        receipt(
            RUN,
            "admitted",
            1,
            json!({
                "claimant":"fixture-writer","epochs":{"sample:BUILD":1},"computer":"fixture-local",
                "branch":"refs/heads/batch/fixture","base_commit":HEAD
            }),
        ),
    );
    save::<Vote>(
        root.path(),
        receipt(
            RUN,
            "accepted",
            1,
            json!({
                "head":HEAD,"basis":HEAD,"waiting":[],"seats":[{
                    "computer":"fixture-review","run_id":"run-review","served_family":"example","from":HEAD,
                    "through":HEAD,"verdict":"accept","high":0,"med":0,"low":0,"guarded_paths":"none"
                }]
            }),
        ),
    );
    let first = selected(root.path());
    assert_eq!(first.run, RUN);
    assert!(matches!(first.pick, Fact::Recorded(_)));
    assert!(matches!(first.admission, Fact::Recorded(_)));
    assert!(matches!(first.review, Fact::Recorded(_)));
    assert!(matches!(first.install, Fact::Recorded(_)));
    assert!(matches!(first.close, Fact::Recorded(_)));

    merge(root.path(), 2, NEXT_HEAD, NEXT_MERGE);
    let second = selected(root.path());
    let Fact::Recorded(land) = &second.land else {
        panic!("new merge should be proven")
    };
    assert_eq!(land.detail.merge_commit.as_deref(), Some(NEXT_MERGE));
    assert!(matches!(&second.install, Fact::Waiting(reason) if reason.contains("selected merge")));
    assert!(matches!(&second.close, Fact::Waiting(_)));
    assert!(chain_record::read::<Install>(root.path(), RUN)
        .unwrap()
        .is_some());
    assert!(chain_record::read::<Outcome>(root.path(), RUN)
        .unwrap()
        .is_some());
}

/// Writer-side and canonical queue paths both keep incomplete merges pending.
#[test]
fn incomplete_merge_is_pending_on_both_receipt_routes() {
    let root = tempfile::tempdir().unwrap();
    local_run(root.path(), RUN);
    merge(root.path(), 1, HEAD, MERGE);
    let chain = root.path().join("runs").join(RUN).join("chain");
    let queue = chain.join(LandingQueue::FILE);
    fs::remove_file(&queue).unwrap();
    for field in ["merge_commit", "merge_run_id", "merge_time"] {
        let mut proof = receipt(RUN, "merged", 1, landing(HEAD, MERGE));
        proof[field] = Value::Null;
        fs::write(chain.join(Landing::FILE), proof.to_string()).unwrap();
        assert!(
            matches!(selected(root.path()).land, Fact::Waiting(_)),
            "{field}"
        );
        fs::write(&queue, proof.to_string()).unwrap();
        assert!(
            matches!(selected(root.path()).land, Fact::Waiting(_)),
            "{field}"
        );
        fs::remove_file(&queue).unwrap();
    }

    save::<Landing>(root.path(), receipt(RUN, "merged", 2, landing(HEAD, MERGE)));
    assert!(matches!(selected(root.path()).land, Fact::Recorded(_)));
    let mut bad_queue = receipt(RUN, "merged", 1, landing(HEAD, MERGE));
    bad_queue["merge_run_id"] = Value::Null;
    fs::write(queue, bad_queue.to_string()).unwrap();
    assert!(matches!(selected(root.path()).land, Fact::Waiting(_)));
    for file in [Landing::FILE, Write::FILE] {
        fs::remove_file(chain.join(file)).unwrap();
    }
    assert!(chain_record::read::<LandingQueue>(root.path(), RUN).is_err());
    assert!(
        matches!(selected(root.path()).land, Fact::Waiting(reason) if reason.contains("pending"))
    );
}

/// Match the compact owner-poll wire shape, which carries no batch, repo, or roster.
fn remote_writer(root: &Path, run: &str) {
    let lifecycle = root.join("run-lifecycle");
    fs::create_dir_all(&lifecycle).unwrap();
    fs::write(
        lifecycle.join("owner-projection.json"),
        json!({
            "hosts":{"fixture-remote":{"cursor":1,"current_at":200,"runs":{(run):{
                "run_id":run,"role":"implement","run_kind":"native-codex","item_key":null,
                "generation":1,"started":100,"status":"running"
            }}}},
            "imports_tracked":true
        })
        .to_string(),
    )
    .unwrap();
}

/// Unverified or unreadable receipts have no batch identity. Verified receipts may supply it.
#[test]
fn remote_wire_needs_verified_receipt_identity_and_keeps_unreadable_stages() {
    let root = tempfile::tempdir().unwrap();
    remote_writer(root.path(), RUN);
    let without_chain = projection(root.path());
    assert!(without_chain.batches.is_empty());
    assert!(without_chain.issues.is_empty());

    let owner = root.path().join("run-lifecycle/owner-projection.json");
    let mut snapshot: Value = serde_json::from_slice(&fs::read(&owner).unwrap()).unwrap();
    snapshot["padding"] =
        json!("x".repeat(pg_worker_core::run::record_file::MAX_RECORD_BYTES as usize));
    snapshot["hosts"]["fixture-remote"]["runs"]["run-review"] =
        json!({"run_id":"run-review","role":"review"});
    fs::write(&owner, snapshot.to_string()).unwrap();

    let admission = receipt(
        RUN,
        "admitted",
        1,
        json!({
            "claimant":"fixture-writer","epochs":{"sample:BUILD":1},
            "computer":"fixture-remote","branch":"refs/heads/batch/fixture","base_commit":HEAD
        }),
    );
    chain_record::import(
        root.path(),
        RUN,
        "fixture-foreign",
        Admission::FILE,
        &admission,
        false,
    )
    .unwrap();
    assert!(projection(root.path()).batches.is_empty());
    let chain = root.path().join("runs").join(RUN).join("chain");
    fs::remove_file(chain.join(Admission::FILE)).unwrap();
    chain_record::import(
        root.path(),
        RUN,
        "fixture-remote",
        Admission::FILE,
        &admission,
        false,
    )
    .unwrap();
    fs::write(chain.join(Write::FILE), "{").unwrap();
    assert!(!projection(root.path())
        .issues
        .contains(&Issue::Unidentified("run-review".into())));
    let attempt = selected(root.path());
    assert_eq!(attempt.computer, "fixture-remote");
    assert_eq!(attempt.items, ["sample:BUILD"]);
    assert!(matches!(attempt.write, Fact::Unreadable));

    fs::OpenOptions::new()
        .write(true)
        .open(owner)
        .unwrap()
        .set_len(128 * 1024 * 1024)
        .unwrap();
    let unavailable = projection(root.path());
    assert!(unavailable.batches.is_empty());
    assert!(unavailable.issues.contains(&Issue::OwnerSnapshot));
}

/// A cross-host retry with a lower wall clock cannot silently lose its proof row.
#[test]
fn different_computers_do_not_rank_attempts_by_wall_clock() {
    let root = tempfile::tempdir().unwrap();
    local_run(root.path(), RUN);
    merge(root.path(), 1, HEAD, MERGE);
    let remote = "run-second";
    remote_writer(root.path(), remote);
    let pick = receipt(
        remote,
        "picked",
        1,
        json!({
            "wish":"sample:WISH","card_digest":"digest","brief_digest":"digest",
            "created":AT,"expires":AT,"start_given_by":"fixture"
        }),
    );
    chain_record::import(
        root.path(),
        remote,
        "fixture-remote",
        Pick::FILE,
        &pick,
        false,
    )
    .unwrap();
    assert!(matches!(
        &projection(root.path()).batches["batch-sample"],
        Selection::Ambiguous(roster) if roster.contains("sample:BUILD")
    ));
}

#[path = "batches_regressions.rs"]
mod regressions;
