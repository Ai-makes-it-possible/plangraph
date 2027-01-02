use super::tests::{args, fixture, git, host, services, ITEMS};
use super::*;
use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::json;
use std::{fs, path::Path};

/// Write the class list a fix round owes for the reviewed head, as a writer does in its turn.
pub(super) fn write_fix_status(dir: &Path) {
    let record =
        commands::read_record(&dir.parent().unwrap().join("runs/run-fixture/record.json")).unwrap();
    if let Some(head) = record["writer_fix_round"]["reviewed_head"].as_str() {
        let path = record["writer_status_path"].as_str().unwrap();
        fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
        fs::write(
            path,
            format!("CLASS {head}/1 | fixture | searched: fixture.txt::writer | none\n"),
        )
        .unwrap();
    }
}

/// The batch fixture at a head whose check is red, its items claimed.
fn red_batch() -> (tempfile::TempDir, Actions, String) {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let brief = root.path().join("brief.md");
    fs::write(&brief, "fixture prompt\n").unwrap();
    fs::write(repo.join("fixture-red"), "red\n").unwrap();
    git(&repo, &["add", "fixture-red"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "red",
        ],
    );
    // The red commit is the batch base on the remote's main, as the fixture's base is.
    git(&repo, &["push", "-q", "origin", "main"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let pinned = "refs/plangraph/native/run-fixture/base";
    git(&repo, &["update-ref", pinned, &head]);
    let provider = tools.join("provider");
    write_private_executable(&provider, "#!/bin/sh\nexit 0\n");
    let record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running",
        "repo":repo,"cwd":repo,"review_dir":run.join("reviews"),
        "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
        "base_ref":"refs/heads/main",
    });
    let args = args(&run, &repo, &brief, &provider, &head);
    let items: Vec<String> = ITEMS.map(str::to_owned).into();
    let mut actions = Actions::new(
        host(root.path(), &run, &repo, &tools),
        record,
        services(root.path(), &run, &tools, &head),
        &args,
        "lane/fixture".into(),
    );
    actions.claim(&items).unwrap();
    actions.record["batch_review_receipts"]["run-accept"] =
        json!({"run_id":"run-accept","head":head,"verdict":"ACCEPT"});
    (root, actions, head)
}

/// A batch whose first check fails is no longer counted as unbuilt.
#[test]
fn a_failed_first_batch_check_is_recorded_as_ended() {
    let (_root, mut actions, head) = red_batch();
    // Red tests after the ACCEPT lead back to the repair with their output as the finding.
    let red = actions
        .fast_checks(&head, "run-accept")
        .unwrap()
        .red
        .expect("red tests name their finding");
    let receipt = &actions.record["batch_review_receipts"][&red];
    assert_eq!(receipt["verdict"], "REQUEST_CHANGES");
    let failure = receipt["text"].as_str().unwrap();
    for row in ["fixture::test_red", "fixture panic on stdout"] {
        assert!(failure.contains(row), "missing {row} in {failure}");
    }
    assert_eq!(actions.record["first_check_ended"], true, "{failure}");
    assert!(
        actions.record["fast_checks"].is_null(),
        "no green record for red tests"
    );
}

/// Red output reaches the writer model redacted and capped, the tail kept.
#[test]
fn red_test_output_reaches_the_writer_redacted_and_capped_from_the_tail() {
    let (_root, mut actions, head) = red_batch();
    let output = format!(
        "{}API_TOKEN=hunter2hunter2hunter2\nlast failing line",
        "filler line\n".repeat(5000)
    );
    let red = actions.red_checks(&head, &output).unwrap().red.unwrap();
    let text = actions.record["batch_review_receipts"][&red]["text"]
        .as_str()
        .unwrap();
    assert!(!text.contains("hunter2hunter2"), "{text}");
    assert!(text.contains("last failing line"));
    assert!(text.len() < 30_000, "{}", text.len());
}

/// A marker of an older attempt is no red of this one: an infrastructure failure is tried again.
#[test]
fn an_old_marker_does_not_turn_an_infrastructure_failure_into_a_repair_round() {
    let (_root, mut actions, head) = red_batch();
    let stamp = actions.host.stamp(&head).unwrap();
    // A directory in the place of the stamp fails the run before any check program starts.
    fs::create_dir_all(&stamp).unwrap();
    fs::write(stamp.with_extension("ran"), "1").unwrap();
    assert!(actions.fast_checks(&head, "run-accept").is_err());
    assert!(
        actions.record["batch_review_receipts"]
            .as_object()
            .unwrap()
            .values()
            .all(|receipt| receipt["verdict"] != "REQUEST_CHANGES"),
        "no repair round for an infrastructure failure"
    );
}

/// A step that fails before the check program is launched leaves the batch unbuilt.
#[test]
fn a_batch_whose_check_was_never_launched_stays_unbuilt() {
    let (root, mut actions, head) = red_batch();
    fs::write(root.path().join("repo/.git/fast-checks"), "in the way\n").unwrap();
    let failure = actions.fast_checks(&head, "run-accept").unwrap_err();
    assert!(failure.contains("os error 20"), "{failure}");
    assert!(actions.record["first_check_ended"].is_null(), "{failure}");
}
