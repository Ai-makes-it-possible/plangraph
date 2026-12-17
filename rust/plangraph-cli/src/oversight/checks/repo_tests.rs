use super::repo::{candidates, red_signals, Candidate};
use crate::land::{
    main_gh,
    main_state::{Attempt, Job, Run},
};
use crate::oversight::finding::Severity;
use pg_worker_core::{fast_check_stamp::full, git_test_support, worktree};
use serde_json::json;
use sha2::{Digest, Sha256};

#[test]
fn red_required_job_for_15_min_fires() {
    let matrix = main_gh::matrix_from_toml(main_gh::MATRIX).unwrap();
    let runs = vec![Run {
        id: 1,
        event: "push".into(),
        refname: "main".into(),
        fast: false,
        attempts: vec![Attempt {
            number: 1,
            status: "completed".into(),
            conclusion: Some("failure".into()),
            started: 100,
            concluded: 1000,
            tier: "hosted".into(),
            jobs: vec![Job {
                name: "ci-gate".into(),
                conclusion: Some("failure".into()),
                partial_log: false,
                tests: vec![],
            }],
        }],
    }];
    let (early, previous) = red_signals(&runs, &matrix, &Default::default(), 1899, 900);
    assert!(early.is_empty());
    assert_eq!(
        red_signals(&runs, &matrix, &previous, 1900, 900).0[0].severity,
        Severity::Urgent
    );
}

/// A later train-branch success cannot clear a red required check on main.
#[test]
fn main_red_ignores_later_success_on_another_ref() {
    let matrix = main_gh::matrix_from_toml(main_gh::MATRIX).unwrap();
    let red = Run {
        id: 1,
        event: "push".into(),
        refname: "main".into(),
        fast: false,
        attempts: vec![Attempt {
            number: 1,
            status: "completed".into(),
            conclusion: Some("failure".into()),
            started: 100,
            concluded: 1000,
            tier: "hosted".into(),
            jobs: vec![Job {
                name: "ci-gate".into(),
                conclusion: Some("failure".into()),
                partial_log: false,
                tests: vec![],
            }],
        }],
    };
    let mut green = red.clone();
    green.id = 2;
    green.attempts[0].concluded = 1100;
    green.attempts[0].conclusion = Some("success".into());
    green.attempts[0].jobs[0].conclusion = Some("success".into());
    for fast in [false, true] {
        green.fast = fast;
        green.refname = "land/train-fixture".into();
        let (signals, _) = red_signals(
            &[red.clone(), green.clone()],
            &matrix,
            &Default::default(),
            1900,
            900,
        );
        assert_eq!(signals.len(), 1);
        assert_eq!(signals[0].evidence["run"], 1);
    }
    // A tested fast-forward needs both generations, including full CI on its original branch.
    green.fast = false;
    let mut fast = red.clone();
    fast.fast = true;
    fast.attempts[0].tier = "fast".into();
    let (signals, _) = red_signals(
        &[fast.clone(), green.clone()],
        &matrix,
        &Default::default(),
        1900,
        900,
    );
    assert_eq!(signals.len(), 1);
    fast.attempts[0].jobs[0].conclusion = Some("success".into());
    green.attempts[0].concluded = 1000;
    green.attempts[0].jobs[0].conclusion = Some("failure".into());
    let (signals, _) = red_signals(&[fast, green], &matrix, &Default::default(), 1900, 900);
    assert_eq!(signals[0].evidence["run"], 2);
}

/// Create an observable integration head with a tracked full-suite policy.
fn candidate() -> (tempfile::TempDir, Candidate) {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = git_test_support::command(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "-b", "fixture"]);
    let policy = repo.path().join(full::POLICY_PATH);
    std::fs::create_dir_all(policy.parent().unwrap()).unwrap();
    std::fs::write(policy, r#"{"required_suites":["required"]}"#).unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "Integration candidate"]);
    let candidate = Candidate {
        branch: "batch/fixture".into(),
        head: git(&["rev-parse", "HEAD"]),
        tree: git(&["rev-parse", "HEAD^{tree}"]),
        seen: 1000,
        urgent: true,
    };
    (repo, candidate)
}

/// An overdue candidate without a published receipt has a finding pinned to its head.
#[test]
fn candidate_without_full_stamp_fires() {
    let (repo, row) = candidate();
    let finding = candidates(
        repo.path(),
        std::slice::from_ref(&row),
        2800,
        1800,
        full::verify_recorded,
    );
    assert_eq!(finding[0].severity, Severity::Urgent);
    assert_eq!(finding[0].evidence["head"], row.head);
}

/// Accept the publication schema and report stale or mismatched evidence.
#[test]
fn stamp_for_other_head_does_not_count() {
    let (repo, row) = candidate();
    let config = tempfile::tempdir().unwrap();
    let registry_path = config.path().join("hosts.json");
    std::fs::write(
        &registry_path,
        include_str!("../../../../../docs/schemas/examples/hosts.example.json"),
    )
    .unwrap();
    let registry = pg_worker_core::hosts::HostRegistry::load(&registry_path).unwrap();
    let host = &registry
        .hosts
        .iter()
        .find(|host| !host.inventory_only() && host.repo("plangraph").is_some())
        .unwrap()
        .id;
    let right = json!({
        "kind":"full", "source":"registered_host", "version":1,
        "head":row.head, "tree":row.tree, "host":host,
        "run_id":"fixture-run", "job_id":"fixture-job", "exit":0,
        "required_suites":["required"], "suites":[{"id":"required","cases":4,"exit":0}],
        "finished_at":1700, "expires_at":3000
    });
    let path = worktree::fast_check_stamp(repo.path(), &row.head)
        .unwrap()
        .with_extension("full.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let observe = |row: &Candidate, now| {
        candidates(
            repo.path(),
            std::slice::from_ref(row),
            now,
            1800,
            |repo, head, now| full::verify_recorded_with_registry(repo, head, now, &registry_path),
        )
    };
    let check = |stamp: &serde_json::Value| {
        std::fs::write(&path, serde_json::to_vec(stamp).unwrap()).unwrap();
        observe(&row, 2800)
    };
    assert_eq!(check(&right).len(), 1);
    let report_path = config.path().join("report.json");
    let bytes = serde_json::to_vec(&right).unwrap();
    std::fs::write(&report_path, &bytes).unwrap();
    full::publish(
        repo.path(),
        &registry_path,
        &full::Expected {
            repo_id: "plangraph",
            head: &row.head,
            host,
            run_id: "fixture-run",
            job_id: "fixture-job",
            sha256: &format!("{:x}", Sha256::digest(bytes)),
            now: 2800,
        },
        &report_path,
    )
    .unwrap();
    assert!(check(&right).is_empty());
    let mut different_tree = row.clone();
    different_tree.tree = "c".repeat(40);
    assert_eq!(observe(&different_tree, 2800).len(), 1);
    assert_eq!(observe(&row, 3000).len(), 1);
    for (field, other) in [
        ("head", json!("b".repeat(40))),
        ("tree", json!("d".repeat(40))),
        ("suites", json!([])),
        ("expires_at", json!(2800)),
    ] {
        let mut wrong = right.clone();
        wrong[field] = other;
        assert_eq!(check(&wrong).len(), 1, "{field}");
    }
}
