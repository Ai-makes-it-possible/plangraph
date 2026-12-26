use super::*;
use pg_worker_core::run::{
    chain_record::{Common, ItemRevision, Landing as Merge},
    record::{RunRecord, Status},
};
use serde_json::json;

const KEY: &str = "fixture:ITEM";
const REPO: &str = "fixture/repo";
const WATCH_PLAN: &str = r#"key = "fixture:ITEM"
[[checks]]
point = "Release reports ready"
live = { command = ["probe"], expected = "ready", timeout_secs = 2, computers = ["node-a"] }
"#;

/// Pin two landed commits in an independent fixture repository.
fn tree() -> (tempfile::TempDir, String, String) {
    tree_with(|_| ())
}

/// Put optional fixture sources on main before either landing.
fn tree_with(files: impl FnOnce(&Path)) -> (tempfile::TempDir, String, String) {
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
        source.git(&["add", "."]).unwrap();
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
    files(repo.path());
    commit("base");
    fs::create_dir_all(repo.path().join("deploy/systemd")).unwrap();
    fs::write(
        repo.path().join("deploy/systemd/pg-feeder.service"),
        "fixture",
    )
    .unwrap();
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
                Ok(None),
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
                Ok(None),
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
            let failure = "cannot look up older landings: merged_pr_missing";
            let refused = catalog.prepare(
                json!({"key": KEY, "done_criteria": "Merged."}),
                Some(repo.path()),
                Err(failure.into()),
                BTreeSet::new(),
                false,
            );
            let now = Utc::now();
            assert!(matches!(
                refused.disposition(&item, true, Some(now + chrono::Duration::hours(1)), now),
                crate::close_proof::Disposition::Refuse(_)
            ));
            assert!(refused.details.iter().any(|detail| detail == failure));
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
            Ok(None),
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

#[test]
/// A legacy merge newer than the recorded landing leaves a stable preparation snapshot.
fn close_proof_regression_waiting_for_landing_pins_existing_install() {
    let (repo, older, newest) = tree();
    let state = tempfile::tempdir().unwrap();
    let recorded = record(state.path(), "run-a", &older, "2026-12-26T12:00:00Z", 1);
    let mut common = recorded.common;
    common.state = "installed".into();
    ChainRecord {
        common,
        step: Install {
            entries: vec![pg_worker_core::run::chain_record::InstallEntry {
                key: KEY.into(),
                computer: "node-a".into(),
                merge_commit: older,
                contains_merge: true,
                activation: "activation-1".into(),
                revision: newest.clone(),
                activated_at_ms: 1,
                acceptance_digest: "a".repeat(64),
                answers: Default::default(),
                watch_start_ms: None,
                watch_end_ms: None,
            }],
        },
    }
    .write(state.path())
    .unwrap();
    let row = json!({"key": KEY, "done_criteria": "Merged.", "review_tier": "none"});
    let catalog = Catalog::read(state.path().into(), None, false);
    let legacy = LegacyLanding {
        merges: vec![newest],
        reviewed: true,
    };
    let prepared = github::with_fixture_command(
        |_, _| Err("CI unavailable".into()),
        || {
            catalog.prepare(
                row.clone(),
                Some(repo.path()),
                Ok(Some(legacy)),
                BTreeSet::new(),
                false,
            )
        },
    );
    assert!(prepared
        .details
        .iter()
        .any(|detail| detail == "waiting for the landing record"));
    assert!(prepared.current(&row));
}

#[test]
/// An installed newest merge inherits the watch length of an older feeder merge.
fn close_proof_regression_keeper_watch_uses_all_landings() {
    use pg_worker_core::run::chain_record::InstallEntry;
    let (repo, older, newest) = tree_with(|repo| {
        fs::create_dir_all(repo.join("acceptance.d")).unwrap();
        fs::write(repo.join("acceptance.d/ITEM.toml"), WATCH_PLAN).unwrap();
        fs::create_dir_all(repo.join("deploy")).unwrap();
        fs::write(
            repo.join("deploy/manifest.toml"),
            "[[binary]]\npackage = 'fixture'\nbin = 'probe'\nhosts = ['all']\nfirst_run = 'probe'\n",
        ).unwrap();
    });
    let state = tempfile::tempdir().unwrap();
    record(state.path(), "run-a", &older, "2026-12-26T12:00:00Z", 1);
    let latest = record(state.path(), "run-b", &newest, "2026-12-26T13:00:00Z", 2);
    let digest = Acceptance::parse("ITEM", WATCH_PLAN.as_bytes())
        .unwrap()
        .digest()
        .to_owned();
    ChainRecord {
        common: pg_worker_core::run::chain_record::Common {
            state: "installed".into(),
            ..latest.common
        },
        step: Install {
            entries: vec![InstallEntry {
                key: KEY.into(),
                computer: "node-a".into(),
                merge_commit: newest.clone(),
                contains_merge: true,
                activation: "activation-1-1".into(),
                revision: newest.clone(),
                activated_at_ms: 1,
                acceptance_digest: digest,
                answers: Default::default(),
                watch_start_ms: None,
                watch_end_ms: None,
            }],
        },
    }
    .write(state.path())
    .unwrap();
    let mut catalog = Catalog::read(state.path().into(), None, false);
    catalog.receipts.insert(
        "node-a".into(),
        Some(json!({
            "revision": newest, "installed_at_ms": 1, "binaries": {"probe": "present"},
            "activation": {"published_at_ms": 1, "computer": "node-a", "repository": REPO},
        })),
    );
    let prepared = github::with_fixture_command(
        |_, _| Err("CI unavailable".into()),
        || {
            catalog.prepare(
                json!({"key": KEY, "done_criteria": "Live: Release reports ready."}),
                Some(repo.path()),
                Ok(None),
                BTreeSet::new(),
                false,
            )
        },
    );
    assert_eq!(prepared.proofs.live.len(), 1, "{:?}", prepared.details);
    assert_eq!(prepared.proofs.live[0].watch_secs, 86400);
}

#[test]
/// Multiple landings share later-run enumeration and reports, and prove each point once.
fn close_proof_regression_multi_landing_reports_are_reused() {
    let (repo, older, newest) = tree_with(|repo| {
        fs::create_dir_all(repo.join("acceptance.d")).unwrap();
        fs::create_dir_all(repo.join("tests")).unwrap();
        fs::write(repo.join("Cargo.toml"), "[package]\nname = 'fixture'\n").unwrap();
        fs::write(
            repo.join("tests/sample.rs"),
            "#[test]\nfn covered() {}\n#[test]\nfn missing() {}\n",
        )
        .unwrap();
        fs::write(
            repo.join("acceptance.d/ITEM.toml"),
            r#"key = "fixture:ITEM"
[[checks]]
point = "Covered"
test = { file = "tests/sample.rs", name = "covered" }
[[checks]]
point = "Missing"
test = { file = "tests/sample.rs", name = "missing" }
"#,
        )
        .unwrap();
    });
    let state = tempfile::tempdir().unwrap();
    record(state.path(), "run-a", &older, "2026-12-26T12:00:00Z", 1);
    record(state.path(), "run-b", &newest, "2026-12-26T13:00:00Z", 2);
    let calls = std::rc::Rc::new(std::cell::RefCell::new(BTreeMap::new()));
    let observed = calls.clone();
    let run = move |id, revision: &str| {
        json!({
            "id": id, "event": "merge_group", "head_branch": "gh-readonly-queue/main/fixture",
            "head_repository": {"full_name": REPO}, "status": "completed", "conclusion": "success",
            "path": ".github/workflows/tests.yml", "head_sha": revision, "run_attempt": 1,
        })
    };
    let prepared = github::with_fixture_command(
        move |_, args| match args {
            ["api", path] if path.contains("/actions/runs/") => {
                let id = path.rsplit('/').next().unwrap().parse::<u64>().unwrap();
                Ok(run(id, if id == 1 { &older } else { &newest }).to_string())
            }
            ["api", path] if path.contains("event=merge_group") => {
                *observed.borrow_mut().entry("later".to_owned()).or_insert(0) += 1;
                Ok(json!({"workflow_runs": [run(3, &newest)]}).to_string())
            }
            ["run", "download", id, "--repo", REPO, "--pattern", "rust-junit-shard-*", "--dir", dir] =>
            {
                *observed.borrow_mut().entry(id.to_string()).or_insert(0) += 1;
                let shard = Path::new(dir).join("rust-junit-shard-1");
                fs::create_dir(&shard).unwrap();
                let cases = if *id == "3" {
                    "<testcase name=\"covered\"/>"
                } else {
                    ""
                };
                fs::write(shard.join("junit.xml"), format!("<testsuites><testsuite name=\"fixture::sample\">{cases}</testsuite></testsuites>")).unwrap();
                Ok(String::new())
            }
            _ => panic!("unexpected request {args:?}"),
        },
        || {
            Catalog::read(state.path().into(), None, false).prepare(
                json!({"key": KEY, "done_criteria": "By test: Covered; Missing."}),
                Some(repo.path()),
                Ok(None),
                BTreeSet::new(),
                false,
            )
        },
    );
    assert_eq!(prepared.proofs.tests.len(), 1, "{:?}", prepared.details);
    assert_eq!(prepared.proofs.tests[0].run, 3);
    assert_eq!(
        *calls.borrow(),
        BTreeMap::from(["1", "2", "3", "later"].map(|call| (call.to_owned(), 1)))
    );
}
