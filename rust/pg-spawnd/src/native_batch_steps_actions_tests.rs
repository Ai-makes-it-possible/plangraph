//! Batch action fixtures and review/fix replay tests.
use super::*;
use crate::native_writer_host::{test_seam, Host};
use pg_spawnd::batch_steps_cli::Args;
use pg_worker_core::{
    batch_steps::BatchSteps, cargo_build_target::Placement,
    executable_test_support::write_private_executable,
};
use serde_json::json;
use std::{fs, path::Path};

pub(super) const ITEMS: [&str; 1] = ["demo:ONE"];
const SESSION: &str = "writer-session";

pub(super) fn git(dir: &Path, args: &[&str]) -> String {
    let mut command = pg_worker_core::git_test_support::command(dir);
    command
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args);
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

pub(in crate::native_writer_host) fn node(name: &str) -> Vec<String> {
    vec![
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        "--exact".into(),
        format!("native_writer_host::batch_steps_actions::tests::{name}"),
        "--nocapture".into(),
    ]
}

pub(in crate::native_writer_host) fn services(
    root: &Path,
    run: &Path,
    tools: &Path,
    base: &str,
) -> Services {
    Services {
        repo: "demo/repo".into(),
        batch: "fixture".into(),
        base: base.into(),
        run_id: "run-fixture".into(),
        repo_dir: root.into(),
        tool_path: format!("{}:/usr/bin:/bin", tools.display()),
        claim_path: run.join("batch-steps-claim.json"),
        ci: tools.join("ci"),
        train: tools.join("train"),
        adoption: None,
    }
}

pub(in crate::native_writer_host) fn args(
    run: &Path,
    repo: &Path,
    brief: &Path,
    provider: &Path,
    base: &str,
) -> Args {
    Args {
        repo: repo.into(),
        batch_key: "fixture".into(),
        items: ITEMS.map(str::to_owned).to_vec(),
        base: base.into(),
        brief: brief.into(),
        steps: run.join("steps.json"),
        request: run.join("native-request.json"),
        ci_class_command: provider.into(),
        train_join_command: provider.into(),
    }
}

/// Assign the item used by the test writer's commit trailer.
pub(super) fn request() -> Value {
    json!({"prompt":format!("fixture prompt\nPlan item: {}\n", ITEMS[0]),"card":{}})
}

pub(in crate::native_writer_host) fn host(
    root: &Path,
    run: &Path,
    repo: &Path,
    tools: &Path,
) -> Host {
    let record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running",
        "repo":repo,"cwd":repo,"review_dir":run.join("reviews"),
        "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
        "base_ref":"refs/heads/main",
        "cargo_build": Placement::legacy(root.join("cargo")),
    });
    let mut host = Host::from_request(&request(), &record, run.join("record.json")).unwrap();
    host.fast_checks_stand_in = crate::native_writer_host::review_tests::stand_in_argv();
    host
}

/// What a test host runs in place of a Codex turn: this executable commits one fixture
/// change and prints the bound session id.
#[test]
fn turn_stand_in() {
    if std::env::var_os("PLANGRAPH_STAND_IN_SESSION").is_none() {
        return;
    }
    let dir = std::env::current_dir().unwrap();
    let counter = dir.parent().unwrap().join("turn-count");
    let turn = fs::read_to_string(&counter)
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .unwrap_or(0)
        + 1;
    fs::write(&counter, turn.to_string()).unwrap();
    super::marker_tests::write_fix_status(&dir);
    fs::write(dir.join("fixture.txt"), format!("turn {turn}\n")).unwrap();
    let mut command = pg_worker_core::git_test_support::command(&dir);
    command.args([
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "add",
        "fixture.txt",
    ]);
    assert!(command.output().unwrap().status.success());
    git(
        &dir,
        &[
            "commit",
            "-qm",
            &format!("writer turn\n\nPlan-Item: {}", ITEMS[0]),
        ],
    );
    println!("SESSION: {}", SESSION);
}

/// What a test host runs in place of the review seat: a stale basis once, then a finding,
/// then an acceptance, all for the requested head.
#[test]
fn review_stand_in() {
    if std::env::var_os("PLANGRAPH_STAND_IN_REVIEW_HEAD").is_none() {
        return;
    }
    let head = std::env::var("PLANGRAPH_STAND_IN_REVIEW_HEAD").unwrap();
    let dir = std::env::current_dir().unwrap();
    let counter = dir.parent().unwrap().join("review-count");
    let round = fs::read_to_string(&counter)
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .unwrap_or(0)
        + 1;
    fs::write(&counter, round.to_string()).unwrap();
    let answer = match round {
        1 => json!({"status":"base_stale","head":head,
            "reason":"base_stale: native review basis changed after fast checks"}),
        2 => json!({"run_id":"run-review1","head":head,"verdict":"REQUEST_CHANGES",
            "text":"HIGH fixture.txt:1 - fixture finding\n"}),
        _ => json!({"run_id":"run-review2","head":head,"verdict":"ACCEPT",
            "text":"FIXED fixture.txt:1 - fixture finding\n"}),
    };
    println!("{answer}");
}

/// What a test host runs in place of a review seat that never finds a stable basis.
#[test]
fn stale_review_stand_in() {
    if std::env::var_os("PLANGRAPH_STAND_IN_REVIEW_HEAD").is_none() {
        return;
    }
    let head = std::env::var("PLANGRAPH_STAND_IN_REVIEW_HEAD").unwrap();
    let dir = std::env::current_dir().unwrap();
    let counter = dir.parent().unwrap().join("stale-count");
    let round = fs::read_to_string(&counter)
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .unwrap_or(0)
        + 1;
    fs::write(&counter, round.to_string()).unwrap();
    println!(
        "{}",
        json!({"status":"base_stale","head":head,
            "reason":"base_stale: native review basis changed after fast checks"})
    );
}

/// What a test host runs in place of a review seat that accepts the requested head.
#[test]
fn accept_review_stand_in() {
    if std::env::var_os("PLANGRAPH_STAND_IN_REVIEW_HEAD").is_none() {
        return;
    }
    let head = std::env::var("PLANGRAPH_STAND_IN_REVIEW_HEAD").unwrap();
    println!(
        "{}",
        json!({"run_id":"run-accept1","head":head,"verdict":"ACCEPT",
            "text":"FIXED fixture.txt:1 - fixture finding\n"})
    );
}

pub(in crate::native_writer_host) fn fixture(
) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let run = root.path().join("runs/run-fixture");
    fs::create_dir_all(&run).unwrap();
    let repo = root.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let remote = root.path().join("origin.git");
    git(
        root.path(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    git(&repo, &["init", "-q", "-b", "main"]);
    git(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    fs::write(repo.join("fixture.txt"), "base\n").unwrap();
    git(&repo, &["add", "fixture.txt"]);
    git(&repo, &["commit", "-qm", "base"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    git(
        &repo,
        &[
            "update-ref",
            "refs/plangraph/native/run-fixture/base",
            &base,
        ],
    );
    let tools = root.path().join("tools");
    fs::create_dir(&tools).unwrap();
    write_private_executable(
        tools.join("pg"),
        "#!/bin/sh\ncase \"$1\" in\nclaim-batch|heartbeat-batch)\n  printf '%s\\n' '{\"results\":[{\"key\":\"demo:ONE\",\"epoch\":7,\"lease_until\":\"2099-01-01T00:00:00Z\"}]}'\n  ;;\n*) exit 99;;\nesac\n",
    );
    (root, run, tools)
}

#[test]
fn review_base_stale_retries_stop_at_the_native_review_try_budget() {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let brief = root.path().join("brief.md");
    fs::write(&brief, "fixture prompt\n").unwrap();
    let provider = tools.join("provider");
    write_private_executable(&provider, "#!/bin/sh\nexit 0\n");
    let head = git(&repo, &["rev-parse", "HEAD"]);
    fs::create_dir_all(run.join("cargo")).unwrap();
    let record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running",
        "repo":repo,"cwd":repo,"review_dir":run.join("reviews"),
        "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
        "base_ref":"refs/heads/main",
        "cargo_build": Placement::legacy(run.join("cargo")),
    });
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    let args = args(&run, &repo, &brief, &provider, &head);
    let items: Vec<String> = ITEMS.map(str::to_owned).into();
    let _stand_ins = test_seam::install(None, Some(node("stale_review_stand_in")));
    let mut actions = Actions::new(
        host(root.path(), &run, &repo, &tools),
        record.clone(),
        services(root.path(), &run, &tools, &head),
        &args,
        "lane/fixture".into(),
    );
    actions.claim(&items).unwrap();
    let checks = actions.fast_checks(&head).unwrap();
    let error = actions.review(&head, &checks.stamp).unwrap_err();
    assert_eq!(error, "waiting for a review seat");
    assert!(actions.review_wait().unwrap().0.starts_with("base_stale:"));
    assert_eq!(
        fs::read_to_string(root.path().join("stale-count")).unwrap(),
        "3"
    );
    assert_eq!(actions.record["review_base_retry"]["status"], "base_stale");
}

#[test]
fn native_write_review_fix_accept_replays_on_the_same_session_after_restart() {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let repo_text = repo.to_str().unwrap().to_owned();
    let brief = root.path().join("brief.md");
    fs::write(&brief, "fixture prompt\n").unwrap();
    let provider = tools.join("provider");
    write_private_executable(&provider, "#!/bin/sh\nexit 0\n");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    fs::create_dir_all(run.join("cargo")).unwrap();
    let record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running",
        "repo":repo,"cwd":repo,"review_dir":run.join("reviews"),
        "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
        "base_ref":"refs/heads/main",
        "cargo_build": Placement::legacy(run.join("cargo")),
    });
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    let args = args(&run, &repo, &brief, &provider, &base);
    let items: Vec<String> = ITEMS.map(str::to_owned).into();
    let _stand_ins = test_seam::install(Some(node("turn_stand_in")), Some(node("review_stand_in")));

    let mut actions = Actions::new(
        host(root.path(), &run, &repo, &tools),
        record.clone(),
        services(root.path(), &run, &tools, &base),
        &args,
        "lane/fixture".into(),
    );
    let claim = actions.claim(&items).unwrap();
    let written = actions.write(&repo_text, &brief.to_string_lossy()).unwrap();
    let (head1, session) = (written.head, written.session);
    assert_eq!(session, SESSION);
    let checks = actions.fast_checks(&head1).unwrap();
    let review = actions.review(&head1, &checks.stamp).unwrap();
    assert!(matches!(review.verdict, Verdict::RequestChanges));
    // The first review reported a changed basis; the retry re-ran fast checks and reviewed again.
    assert_eq!(
        fs::read_to_string(root.path().join("review-count")).unwrap(),
        "2"
    );
    assert_eq!(actions.record["review_base_retry"]["status"], "base_stale");
    let fixed = actions.fix(&head1, &session, &review.review).unwrap();
    let head2 = fixed.head;
    assert_ne!(head2, head1);

    let saved: BatchSteps = serde_json::from_value(json!({
        "version":1,"repo":"demo/repo","batch_key":"fixture",
        "rows":[
            {"step":{"type":"claim","items":items.clone(),"result":{"status":"completed","output":{"claim":claim.claim.clone()}}},
             "stage":{"step_index":0,"attempt":1,"started_at_ms":0,"ended_at_ms":0}},
            {"step":{"type":"worktree","claim":claim.claim.clone(),"base":args.base.clone(),
                "result":{"status":"completed","output":{"worktree":repo_text.clone()}}},
             "stage":{"step_index":1,"attempt":1,"started_at_ms":1,"ended_at_ms":1}},
            {"step":{"type":"write","worktree":repo_text.clone(),"brief":brief.to_string_lossy(),
                "result":{"status":"completed","output":{"head":head1.clone(),"session":session.clone()}}},
             "stage":{"step_index":2,"attempt":1,"started_at_ms":2,"ended_at_ms":2}},
            {"step":{"type":"fast_checks","head":head1.clone(),
                "result":{"status":"completed","output":{"stamp":checks.stamp.clone()}}},
             "stage":{"step_index":3,"attempt":1,"started_at_ms":3,"ended_at_ms":3}},
            {"step":{"type":"review","head":head1.clone(),"stamp":checks.stamp.clone(),
                "result":{"status":"completed","output":{"verdict":"request_changes","review":review.review.clone()}}},
             "stage":{"step_index":4,"attempt":1,"started_at_ms":4,"ended_at_ms":4}},
            {"step":{"type":"fix","head":head1,"session":session.clone(),"review":review.review.clone(),
                "result":{"status":"completed","output":{"head":head2.clone()}}},
             "stage":{"step_index":5,"attempt":1,"started_at_ms":5,"ended_at_ms":5}},
        ]
    }))
    .unwrap();
    saved.validate().unwrap();

    // A restart is a new process: the old writer holds no lease any more.
    drop(actions);
    let restarted: Value =
        serde_json::from_slice(&fs::read(run.join("record.json")).unwrap()).unwrap();
    let mut resumed = Actions::new(
        host(root.path(), &run, &repo, &tools),
        restarted,
        services(root.path(), &run, &tools, &base),
        &args,
        "lane/fixture".into(),
    );
    resumed.restore(&saved).unwrap();
    assert_eq!(resumed.record["session_id"], SESSION);
    let checks = resumed.fast_checks(&head2).unwrap();
    let accepted = resumed.review(&head2, &checks.stamp).unwrap();
    assert!(matches!(accepted.verdict, Verdict::Accept));
    assert_eq!(accepted.review, "run-review2");
    assert_eq!(resumed.record["session_id"], SESSION);
}
