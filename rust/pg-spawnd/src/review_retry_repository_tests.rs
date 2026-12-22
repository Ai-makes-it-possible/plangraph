use super::*;
use crate::checked_run_result::{repository_in, REPOSITORY};
use pg_worker_core::{git_test_support, hosts::RepoEntry};
use std::{cell::Cell, collections::BTreeMap, fs};

/// Run advance with a verified new scope and a registry of real disposable Git roots.
#[test]
fn retry_enrollment_checks_both_repositories_and_keeps_unverified_gap() {
    let root = tempfile::tempdir().unwrap();
    let checkout = |name| root.path().join(name);
    let mut repos = BTreeMap::<String, RepoEntry>::new();
    for name in ["first", "second", "unregistered"] {
        let path = checkout(name);
        fs::create_dir(&path).unwrap();
        assert!(git_test_support::command(&path)
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success());
        if name != "unregistered" {
            repos.insert(
                name.into(),
                serde_json::from_value(json!({"root": path,
                "worktrees_root":"","remote":"","import_roots":[],"cache_env":{}}))
                .unwrap(),
            );
        }
    }
    let head = "a".repeat(40);
    let previous = json!({"id":"primary","harness":"opencode"});
    let next = json!({"id":"fallback","harness":"opencode"});
    for (old, new, pinned, expected) in [
        ("first", "second", None, Err(())),
        ("first", "unregistered", None, Err(())),
        ("unregistered", "first", None, Err(())),
        ("unregistered", "unregistered", None, Ok(None)),
        ("first", "first", None, Ok(Some("first"))),
        ("first", "second", Some("first"), Err(())),
        ("first", "unregistered", Some("first"), Err(())),
        ("first", "first", Some("first"), Ok(Some("first"))),
    ] {
        let mut seed = json!({"role":"review","cwd":checkout(old),
            "attempts":[{"leg":previous,"status":"failed"}],
            "checked_review_result":{"version":1,"attempt":1},"checked_review_gap":"fixture"});
        if let Some(pinned) = pinned {
            seed[REPOSITORY] = json!(pinned);
        }
        let run = new_run_id();
        let mut record = runs::create(root.path(), &run, "fixture", seed, Status::Failed)
            .ok()
            .unwrap();
        let before = record.to_value();
        let launch = crate::launch::LaunchSpec {
            argv: vec!["fixture".into()],
            cwd: checkout(new),
            env: Default::default(),
            stdin: Some("review".into()),
            prompt: Some("review".into()),
            events: None,
            warnings: None,
            max_request_tokens: None,
            split_inline_diff: false,
        };
        let dispatch = crate::cli_review::Dispatch {
            head: head.clone(),
            binding: Some(json!({
                "head_sha":head,"base_sha":"b".repeat(40),"diff_sha256":"c".repeat(64)
            })),
            read_only: false,
        };
        let destination_reads = Cell::new(0);
        let outcome = advance(
            &mut record,
            json!({"card":{}}).as_object().unwrap().clone(),
            &previous,
            1,
            next.clone(),
            (new_job_id(), launch.into(), Some(dispatch), None),
            None,
            None,
            &mut None,
            |card, path| {
                if !card.is_null() {
                    destination_reads.set(destination_reads.get() + 1);
                }
                repository_in(card, path, &repos)
            },
        );
        assert_eq!(destination_reads.get(), 1);
        if let Ok(expected_repository) = expected {
            outcome.unwrap_or_else(|error| {
                panic!("{old} -> {new}: {}", error.into_error_data().message)
            });
            let stored = RunRecord::read(root.path(), &run).unwrap().to_value();
            assert!(crate::checked_run_result::scope(&stored).is_some());
            assert_eq!(stored[REPOSITORY].as_str(), expected_repository);
            assert_eq!(
                stored["checked_review_gap"].as_str(),
                expected_repository
                    .is_none()
                    .then_some("repository_unverified")
            );
            assert!(stored["checked_review_result"].is_null());
        } else {
            assert_eq!(
                outcome
                    .err()
                    .expect("changed repository must stop the retry")
                    .into_error_data()
                    .message,
                "review repository changed between attempts",
                "{old} -> {new}"
            );
            assert_eq!(record.to_value(), before);
        }
    }
}
