use super::*;
use pg_worker_core::run::{
    chain_record::{Common, ItemRevision, Landing as Merge},
    record::{RunRecord, Status},
};
use serde_json::json;

const KEY: &str = "fixture:ITEM";
const REPO: &str = "fixture/repo";

/// Pin two landed commits in an independent fixture repository.
fn tree() -> (tempfile::TempDir, String, String) {
    let repo = tempfile::tempdir().unwrap();
    let source = Source {
        repo: repo.path(),
        deadline: Instant::now() + Duration::from_secs(10),
    };
    source.git(&["init", "-q"]).unwrap();
    source
        .git(&["remote", "add", "origin", "https://github.com/fixture/repo"])
        .unwrap();
    let commit = |body: &str| {
        fs::write(repo.path().join("change"), body).unwrap();
        source.git(&["add", "change"]).unwrap();
        source
            .git(&[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-qm",
                body,
            ])
            .unwrap();
        source
            .git(&["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned()
    };
    commit("base");
    let older = commit("older");
    let newest = commit("newest");
    source
        .git(&["update-ref", "refs/remotes/origin/main", &newest])
        .unwrap();
    (repo, older, newest)
}

/// Record the queue identity of one landing for this item.
fn record(state: &Path, writer: &str, merge: &str, time: &str, run: u64) -> Landing {
    fs::create_dir_all(state.join("runs").join(writer)).unwrap();
    let landing = Landing {
        common: Common {
            schema: 1,
            attempt: 1,
            batch_id: writer.into(),
            writer_run_id: writer.into(),
            repository: REPO.into(),
            items: vec![ItemRevision {
                key: KEY.into(),
                revision: merge.into(),
            }],
            time: time.into(),
            state: "merged".into(),
            reason: None,
        },
        step: LandingQueue(Merge {
            number: run,
            reviewed_head: merge.into(),
            merge_run_id: Some(run),
            merge_commit: Some(merge.into()),
            merge_time: Some(time.into()),
            since: time.into(),
        }),
    };
    landing.write(state).unwrap();
    landing
}

#[test]
/// The newest of two arrivals drives deployment even if the older writer sorts first.
fn close_proof_regression_two_landings_select_newest() {
    let (repo, older, newest) = tree();
    let state = tempfile::tempdir().unwrap();
    record(state.path(), "run-a", &older, "2026-12-26T12:00:00Z", 1);
    let latest = record(state.path(), "run-b", &newest, "2026-12-26T13:00:00Z", 2);
    let first_green = std::rc::Rc::new(std::cell::Cell::new(true));
    let conclusion = first_green.clone();
    github::with_fixture_command(
        move |_, args| {
            let id: u64 = args[1].rsplit('/').next().unwrap().parse().unwrap();
            Ok(json!({
                "id": id, "event": "merge_group", "head_branch": "gh-readonly-queue/main/fixture",
                "head_repository": {"full_name": REPO}, "status": "completed",
                "conclusion": if id == 1 && !conclusion.get() { "failure" } else { "success" },
                "path": ".github/workflows/tests.yml",
                "head_sha": if id == 1 { &older } else { &newest },
            })
            .to_string())
        },
        || {
            let catalog = Catalog::read(state.path().into(), None, false);
            let prepared = catalog.prepare(
                json!({"key": KEY, "done_criteria": "Merged. CI green.", "review_tier": "none"}),
                Some(repo.path()),
                None,
                BTreeSet::new(),
                false,
            );
            assert_eq!(prepared.landing, Some(latest.clone()));
            assert_eq!(prepared.proofs.ci_run, Some(2));
            assert!(prepared.proofs.review_required);
            assert!(!prepared.proofs.reviewed);
            first_green.set(false);
            let prepared = catalog.prepare(
                json!({"key": KEY, "done_criteria": "Merged.", "review_tier": "none"}),
                Some(repo.path()),
                None,
                BTreeSet::new(),
                false,
            );
            let item = Item {
                key: KEY,
                kind: "lane",
                done: "Merged.",
                evidence_kinds: &[],
            };
            assert_eq!(prepared.landing, Some(latest));
            assert_eq!(prepared.proofs.ci_run, None);
            let refusal = prepared.proofs.decide(&item, None).unwrap_err().to_string();
            assert!(refusal.contains("CI green for every merge"), "{refusal}");
        },
    );
}

#[test]
/// A bad chain file affects its run's item, and unrelated entries under runs have no scope.
fn close_proof_regression_landing_errors_are_scoped() {
    let (repo, _, _) = tree();
    let state = tempfile::tempdir().unwrap();
    let run = state.path().join("runs/run-a");
    fs::create_dir_all(run.join("chain")).unwrap();
    fs::write(run.join("chain/landing-queue.json"), "unreadable").unwrap();
    RunRecord::create(
        state.path(),
        "run-a",
        "node-a",
        json!({"item_keys": [KEY]}).as_object().unwrap().clone(),
        Status::Running,
        1.0,
    )
    .unwrap();
    fs::write(state.path().join("runs/other"), "temporary").unwrap();
    let catalog = Catalog::read(state.path().into(), None, false);
    let prepare = |key| {
        catalog.prepare(
            json!({"key": key, "done_criteria": "Merged."}),
            Some(repo.path()),
            None,
            BTreeSet::new(),
            false,
        )
    };
    let unrelated = prepare("fixture:OTHER");
    assert!(unrelated.plan.is_ok());
    assert!(unrelated
        .details
        .iter()
        .any(|line| line.contains("waiting for the landing record")));
    let affected = prepare(KEY);
    assert!(format!("{:?}", affected.details).contains("landing record is unreadable"));
}
