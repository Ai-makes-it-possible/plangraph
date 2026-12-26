use super::tests::{completed_agy_fixture, finished_review_fixture, finished_review_with, git_ok};
use super::*;
use pg_worker_core::run::record::new_run_id;

/// CLI completion ignores quoted test-gaming metadata.
#[test]
fn cli_review_ignores_quoted_test_gaming_lines() {
    for (field, gaming) in [
        ("TEST_GAMING: no", false),
        ("> TEST_GAMING: no", true),
        ("```text\nTEST_GAMING: no\n```", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let answer = format!("No findings in src/lib.rs:1.\nVERDICT: PASS\n{field}\n");
        let (record, _, _) = completed_agy_fixture(dir.path(), &answer);
        assert_eq!(record.get("verdict"), Some(&json!("pass")));
        assert_eq!(record.get("test_gaming"), Some(&json!(gaming)), "{field}");
    }
}

/// The native writer's driver runs the checks itself, so the pass of a seat it started counts
/// without a test run. The card is caller input: only the driver's ticket in the run folder of a
/// live native writer waives the report.
#[test]
fn only_a_review_the_native_driver_started_passes_without_a_test_run() {
    let answer =
        "No findings in src/lib.rs:1.\nTESTS: none: Bash denied\nVERDICT: PASS\nTEST_GAMING: no\n";
    let leg = json!({"id":"agy-claude-sonnet-5-5-high", "harness":"agy",
                     "model":"claude-sonnet-5-5-high", "family":"claude"});
    let live = json!({"run_kind":"native-codex"});
    for (case, writer, status, ticket_head, verdict) in [
        ("driver", Some(live.clone()), Status::Running, None, "pass"),
        (
            "scoped driver",
            Some(live.clone()),
            Status::Running,
            None,
            "pass",
        ),
        ("no run", None, Status::Running, None, "no_verdict"),
        (
            "ended",
            Some(live.clone()),
            Status::Completed,
            None,
            "no_verdict",
        ),
        (
            "other kind",
            Some(json!({"run_kind":"cli"})),
            Status::Running,
            None,
            "no_verdict",
        ),
        (
            "other head",
            Some(live),
            Status::Running,
            Some("0".repeat(40)),
            "no_verdict",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let run = new_run_id();
        if let Some(metadata) = writer {
            crate::runs::create(dir.path(), &run, "fixture", metadata, status)
                .ok()
                .unwrap();
        }
        let folder = dir.path().join("runs").join(&run);
        std::fs::create_dir_all(&folder).unwrap();
        let (record, _, _) = finished_review_with(dir.path(), answer, leg.clone(), |head| {
            let ticket_head = ticket_head.as_deref().unwrap_or(head);
            let ticket = crate::review_test_evidence::issue_ticket(&folder, ticket_head).unwrap();
            let mut card = json!({"native_review_ticket": ticket});
            let owner = if case == "scoped driver" {
                "native_review_driver"
            } else {
                "native_writer_run"
            };
            card[owner] = json!(run);
            card
        });
        let value = record.to_value();
        assert_eq!(value["verdict"], verdict, "{case}: {value}");
        if verdict == "pass" {
            assert_eq!(value["test_gap"], "none: Bash denied");
        }
    }
    // A run id alone, as any caller can type it, waives nothing.
    let dir = tempfile::tempdir().unwrap();
    let card = json!({"native_writer_run": new_run_id()});
    let (record, _, _) = finished_review_fixture(dir.path(), answer, leg, &card);
    assert_eq!(record.to_value()["reason"], "review_tests_unavailable");
}

#[test]
fn background_only_288_byte_review_is_no_verdict() {
    let dir = tempfile::tempdir().unwrap();
    git_ok(dir.path(), &["init", "-q"]);
    git_ok(
        dir.path(),
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "--allow-empty",
            "-qm",
            "fixture",
        ],
    );
    let head = git(dir.path(), &["rev-parse", "HEAD"]).ok().unwrap();
    let leg = json!({"harness":"agy", "model":"gemini-4-neon-medium", "family":"gemini"});
    let prefix =
        "I am running tests in the background. I will inspect the results when they finish.\n";
    let tail = "\nFINDING none\nVERDICT: PASS\nTEST_GAMING: no\n";
    let answer = format!(
        "{prefix}{}{tail}",
        " ".repeat(288 - prefix.len() - tail.len())
    );
    assert_eq!(answer.len(), 288);
    let mut record = crate::runs::create(
        dir.path(),
        &new_run_id(),
        "fixture",
        json!({"role":"review", "head_sha":head, "cwd":dir.path(), "exit_code":0,
            "attempts":[{"leg":leg,"status":"running"}]}),
        Status::Completed,
    )
    .ok()
    .unwrap();
    let log = record.path().with_file_name("live.log");
    std::fs::write(
        &log,
        format!(
            "{}\n",
            json!({"event":"result", "result":{"status":"SUCCESS", "response":answer}})
        ),
    )
    .unwrap();
    record.set("live_log", json!(log));
    crate::runs::finish(&mut record, Status::Completed, &leg, 1);
    let value = record.to_value();
    assert_eq!(value["verdict"], "no_verdict");
    assert_eq!(value["review_status"], "no_verdict");
    assert_eq!(value["reason"], "weak_verdict");
    assert_ne!(value["attempts"][0]["verdict"], "pass");
}

#[test]
fn review_paths_cover_requested_diff_and_root_commit() {
    let dir = tempfile::tempdir().unwrap();
    git_ok(dir.path(), &["init", "-q"]);
    for name in ["first.txt", "second.txt"] {
        std::fs::write(dir.path().join(name), "reviewed\n").unwrap();
        git_ok(dir.path(), &["add", name]);
        git_ok(
            dir.path(),
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.test",
                "commit",
                "-qm",
                name,
            ],
        );
    }
    let paths = crate::review_citation::diff_paths(dir.path(), Some("HEAD~1"), "HEAD");
    assert_eq!(paths, vec!["second.txt"]);
    assert!(crate::review_citation::names_file(
        "Reviewed second.txt",
        &paths
    ));
    assert!(!crate::review_citation::names_file(
        "Reviewed first.txt",
        &paths
    ));
    assert_eq!(
        crate::review_citation::diff_paths(dir.path(), None, "HEAD~1"),
        vec!["first.txt"]
    );
    assert!(
        crate::review_citation::diff_paths(dir.path(), Some("missing-base"), "HEAD").is_empty()
    );
}
