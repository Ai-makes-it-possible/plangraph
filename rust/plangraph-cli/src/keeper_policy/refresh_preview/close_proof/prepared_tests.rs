use super::*;
use pg_worker_core::run::{
    chain_record::{Common, Item as ChainItem, Landing as Merge},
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
            items: vec![ChainItem {
                key: KEY.into(),
                revision: merge.into(),
            }],
            time: time.parse().unwrap(),
            state: "merged".into(),
            reason: None,
        },
        detail: LandingQueue {
            landing: Merge {
                number: run,
                reviewed_head: merge.into(),
                merge_run_id: Some(run.to_string()),
                merge_commit: Some(merge.into()),
                merge_time: Some(time.parse().unwrap()),
                since: time.parse().unwrap(),
            },
        },
    };
    chain_record::write(state, &landing).unwrap();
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
    let install = Receipt {
        common,
        detail: Install {
            entries: vec![pg_worker_core::run::chain_record::Activation::watched(
                KEY.into(),
                older,
                "node-a".into(),
                "activation-1".into(),
                newest.clone(),
                1,
                "a".repeat(64),
            )],
        },
    };
    chain_record::write(state.path(), &install).unwrap();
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
    use pg_worker_core::run::chain_record::Activation;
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
    let install = Receipt {
        common: pg_worker_core::run::chain_record::Common {
            state: "installed".into(),
            ..latest.common
        },
        detail: Install {
            entries: vec![Activation::watched(
                KEY.into(),
                newest.clone(),
                "node-a".into(),
                "activation-1-1".into(),
                newest.clone(),
                1,
                digest,
            )],
        },
    };
    chain_record::import(
        state.path(),
        "run-b",
        "node-a",
        <Install as chain_record::Step>::FILE,
        &serde_json::to_value(&install).unwrap(),
        false,
    )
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

/// Return the queue workflow response for a single successful merge.
fn green_merge_run(head: &str) -> String {
    json!({
        "id": 1, "event": "merge_group", "head_branch": "gh-readonly-queue/main/fixture",
        "head_repository": {"full_name": REPO}, "status": "completed",
        "conclusion": "success", "path": ".github/workflows/tests.yml", "head_sha": head,
    })
    .to_string()
}

/// The prepared gate verifies the exact head and the other family's covered commit range.
#[test]
fn shared_vote_receipt_proves_review_for_its_exact_head() {
    use pg_worker_core::run::chain_record::Seat;
    use std::{env, process::Command, thread};

    const CHILD: &str = "PG_TEST_SHARED_CLOSE_VOTE";
    if env::var_os(CHILD).is_none() {
        let python = crate::test_python::command();
        let mut child = Command::new(env::current_exe().unwrap());
        crate::test_python::copy_command_env(&python, &mut child);
        let output = child
            .env(CHILD, "1")
            .env("PG_SPAWND_PYTHON", python.get_program())
            .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    }

    let (repo, basis, _) = tree();
    let source = Source {
        repo: repo.path(),
        deadline: Instant::now() + Duration::from_secs(20),
    };
    source
        .git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--amend",
            "-qm",
            "fixture\n\nWriter: gpt-6.2-sol-medium run-fixture",
        ])
        .unwrap();
    let head = source
        .git(&["rev-parse", "HEAD"])
        .unwrap()
        .trim()
        .to_owned();
    source
        .git(&["update-ref", "refs/remotes/origin/main", &head])
        .unwrap();
    let state = tempfile::tempdir().unwrap();
    let writer = "run-voted";
    let landing = record(state.path(), writer, &head, "2026-12-26T12:00:00Z", 1);
    let mut vote = Receipt {
        common: Common {
            state: "accepted".into(),
            ..landing.common
        },
        detail: Vote {
            head: head.clone(),
            basis: json!(basis),
            waiting: vec![],
            seats: vec![Seat {
                computer: "node-b".into(),
                run_id: "run-seat".into(),
                served_family: "anthropic".into(),
                from: basis.clone(),
                through: head.clone(),
                verdict: "pass".into(),
                high: 0,
                med: 0,
                low: 0,
                guarded_paths: String::new(),
            }],
        },
    };
    let catalog = Catalog::read(state.path().into(), None, false);
    let valid_vote = vote.detail.clone();
    let workflow = green_merge_run(&head);
    github::with_fixture_command(
        move |_, _| Ok(workflow.clone()),
        || {
            for case in 0..5 {
                vote.common.attempt = case + 1;
                vote.detail = valid_vote.clone();
                match case {
                    1 => vote.detail.head.clone_from(&basis),
                    2 => vote.detail.seats[0].served_family = "openai".into(),
                    3 => vote.detail.seats[0].through.clone_from(&basis),
                    4 => vote.detail.basis = json!(head),
                    _ => {}
                }
                chain_record::write(state.path(), &vote).unwrap();
                let prepared = catalog.prepare(
                    json!({"key": KEY, "kind": "lane", "done_criteria": "Reviewed outside every writer family.", "review_tier": "required"}),
                    Some(repo.path()), Ok(None), BTreeSet::new(), false,
                );
                assert_eq!(prepared.checked_landings[0].1.as_ref(), Some(&vote));
                assert_eq!(prepared.proofs.reviewed, case == 0, "vote case {case}");
            }
        },
    );
}

/// The controller needs a completed host-sync watch from every computer named by the goal.
#[cfg(target_os = "linux")]
#[test]
fn close_proof_regression_collects_each_installing_computer() {
    use crate::host_sync::release::{activation_id, fixture_watch_on_host};
    use pg_worker_core::run::{chain_record::Step, lifecycle};

    for computers in [r#""node-b""#, r#""node-b", "node-c""#] {
        let (repo, _, merge) = tree_with(|repo| {
            fs::create_dir_all(repo.join("acceptance.d")).unwrap();
            let plan = WATCH_PLAN
                .replace(r#""node-a""#, computers)
                .replace(r#"expected = "ready""#, r#"expected = """#);
            fs::write(repo.join("acceptance.d/ITEM.toml"), plan).unwrap();
            fs::create_dir_all(repo.join("deploy")).unwrap();
            fs::write(repo.join("deploy/manifest.toml"),
                "[[binary]]\npackage = 'fixture'\nbin = 'probe'\nhosts = ['all']\nfirst_run = 'probe'\n",
            ).unwrap();
        });
        let state = tempfile::tempdir().unwrap();
        let writer = "run-writer";
        let merged_at = (Utc::now() - chrono::Duration::hours(3)).to_rfc3339();
        let landing = record(state.path(), writer, &merge, &merged_at, 1);
        let published = landing.common.time.timestamp_millis() as u64 + 1;
        let installed = published - 1;
        let mut catalog = Catalog::read(state.path().into(), None, false);
        catalog.local = Some("node-a".into());
        let item = Item {
            key: KEY,
            kind: "lane",
            done: "Live: Release reports ready.",
            evidence_kinds: &[],
        };
        let passes = |catalog: &Catalog| {
            let workflow = green_merge_run(&merge);
            github::with_fixture_command(
                move |_, _| Ok(workflow.clone()),
                || {
                    let prepared = catalog.prepare(
                    json!({"key": KEY, "kind": item.kind, "done_criteria": item.done, "review_tier": "none"}),
                    Some(repo.path()), Ok(None), BTreeSet::new(), false,
                );
                    assert!(prepared.current(&prepared.row));
                    let decision = prepared
                        .proofs
                        .decide(&item, prepared.plan.as_ref().unwrap().as_ref());
                    if decision.is_ok() {
                        use super::super::outcome::{publish, Publication};
                        use pg_worker_core::run::chain_record::Outcome;
                        publish(Publication::from_prepared(&prepared, None).unwrap()).unwrap();
                        let outcome = chain_record::read::<Outcome>(state.path(), writer)
                            .unwrap()
                            .unwrap();
                        let reference =
                            &outcome.detail.entries[0].proofs["Release reports ready"].reference;
                        for host in ["node-b", "node-c"]
                            .into_iter()
                            .filter(|host| computers.contains(host))
                        {
                            assert!(reference.contains(&format!("install.{host}.json")));
                        }
                    }
                    decision.is_ok()
                },
            )
        };
        let page = lifecycle::page(state.path(), 0).unwrap();
        let queued = &page["rows"][0]["chain"][LandingQueue::FILE];
        let mut watches = Vec::new();
        for host in ["node-b", "node-c"]
            .into_iter()
            .filter(|host| computers.contains(host))
        {
            let worker = tempfile::tempdir().unwrap();
            chain_record::import(
                worker.path(),
                writer,
                "node-a",
                LandingQueue::FILE,
                queued,
                true,
            )
            .unwrap();
            let binaries = fixture_watch_on_host(
                repo.path(),
                worker.path(),
                host,
                &merge,
                published,
                activation_id(published, installed),
            );
            catalog.receipts.insert(host.into(), Some(json!({
                "revision": merge, "binaries": binaries, "installed_at_ms": installed,
                "activation": {"repository": REPO, "computer": host, "published_at_ms": published},
            })));
            let page = lifecycle::page(worker.path(), 0).unwrap();
            let receipt = page["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find_map(|row| row["chain"].get(Install::FILE))
                .expect("worker announced its watch");
            watches.push((host, receipt.clone()));
        }
        for (host, receipt) in watches {
            assert!(!passes(&catalog));
            assert!(chain_record::import(
                state.path(),
                writer,
                "node-a",
                Install::FILE,
                &receipt,
                false
            )
            .is_err());
            assert!(!passes(&catalog));
            chain_record::import(state.path(), writer, host, Install::FILE, &receipt, false)
                .unwrap();
        }
        assert!(passes(&catalog));
    }
}
