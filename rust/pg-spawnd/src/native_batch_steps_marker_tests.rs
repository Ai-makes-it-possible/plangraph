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
    (root, actions, head)
}

/// A batch whose first check fails is no longer counted as unbuilt.
#[test]
fn a_failed_first_batch_check_is_recorded_as_ended() {
    let (_root, mut actions, head) = red_batch();
    let failure = actions.fast_checks(&head).unwrap_err();
    for row in ["fixture::test_red", "fixture panic on stdout"] {
        assert!(failure.contains(row), "missing {row} in {failure}");
    }
    assert_eq!(actions.record["first_check_ended"], true, "{failure}");
}

/// A step that fails before the check program is launched leaves the batch unbuilt.
#[test]
fn a_batch_whose_check_was_never_launched_stays_unbuilt() {
    let (root, mut actions, head) = red_batch();
    fs::write(root.path().join("repo/.git/fast-checks"), "in the way\n").unwrap();
    let failure = actions.fast_checks(&head).unwrap_err();
    assert!(failure.contains("os error 20"), "{failure}");
    assert!(actions.record["first_check_ended"].is_null(), "{failure}");
}

/// A saved step retries a missed start marker once and keeps it in the runner record.
#[test]
fn a_saved_step_retries_supervisor_start_publication() {
    let (_root, mut actions, _) = red_batch();
    actions.record["supervisor_pid"] = json!(std::process::id());
    actions.record["registration_starter_pid"] = json!(1);
    actions.record["supervisor_started"] = json!(false);
    actions.host.save(&actions.record).unwrap();
    actions.publish_start_at_step = true;
    actions.after_saved_step();
    let saved = commands::read_record(&actions.host.record_path).unwrap();
    assert_eq!(saved["supervisor_started"], true);
    assert_eq!(actions.record["supervisor_started"], true);
    assert!(!actions.publish_start_at_step);
}

/// A refusal before the first saved step still projects the launcher's durable release.
#[test]
fn an_ended_supervisor_uses_the_release_receipt_when_start_publication_fails() {
    use super::super::batch_steps::{fail_next_start_publication, publish_supervisor_start};
    use pg_worker_core::run::lifecycle;

    let (_root, mut actions, _) = red_batch();
    actions.record["role"] = json!("implement");
    actions.record["registration_starter_pid"] = json!(1);
    actions.record["supervisor_pid"] = json!(std::process::id());
    actions.record["supervisor_started"] = json!(false);
    actions.host.save(&actions.record).unwrap();
    fail_next_start_publication();
    assert!(!publish_supervisor_start(
        &actions.host.state,
        &actions.host.record_path
    ));
    commands::refuse_start(
        actions.record.clone(),
        &actions.host.record_path,
        8,
        "no drive room".into(),
    )
    .unwrap();
    let before = lifecycle::page(&actions.host.state, 0).unwrap();
    let ended_before = before["rows"].as_array().unwrap().last().unwrap();
    assert_eq!(ended_before["phase"], "ended", "{before}");
    assert_ne!(ended_before["supervisor_started"], true, "{before}");
    let cursor = before["next_cursor"].as_u64().unwrap();
    // The launcher can save its release receipt after the supervisor has already ended.
    lifecycle::publish_native_handoff_release(
        &actions.host.state,
        &actions.host.record_path,
        &actions.record,
    )
    .unwrap();

    let page = lifecycle::page(&actions.host.state, 0).unwrap();
    let rows = page["rows"].as_array().unwrap();
    assert!(rows
        .iter()
        .any(|row| row["phase"] == "started" && row["supervisor_started"] == true));
    let ended = rows.last().unwrap();
    assert_eq!(ended["phase"], "ended", "{ended}");
    assert_eq!(ended["status"], "refused", "{ended}");
    assert_eq!(ended["supervisor_started"], true, "{ended}");
    let update = lifecycle::page(&actions.host.state, cursor).unwrap();
    let released = update["rows"].as_array().unwrap().last().unwrap();
    assert_eq!(released["seq"], cursor + 1, "{update}");
    assert_eq!(released["phase"], "ended", "{update}");
    assert_eq!(released["supervisor_started"], true, "{update}");
}
