//! Shared batch-action fixtures and subprocess stand-ins.
use super::*;
use crate::native_writer_host::{test_seam, Host};
use pg_spawnd::batch_steps_cli::Args;
use pg_worker_core::{
    batch_steps::BatchSteps, cargo_build_target::Placement,
    executable_test_support::write_private_executable,
};
use serde_json::json;
use std::{fs, path::Path};

const ITEMS: [&str; 1] = ["demo:ONE"];
const SESSION: &str = "writer-session";

fn git(dir: &Path, args: &[&str]) -> String {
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

fn node(name: &str) -> Vec<String> {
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

fn services(root: &Path, run: &Path, tools: &Path, base: &str) -> Services {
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

fn args(run: &Path, repo: &Path, brief: &Path, provider: &Path, base: &str) -> Args {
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

fn request() -> Value {
    json!({"prompt":"fixture prompt\n","card":{}})
}

fn host(root: &Path, run: &Path, repo: &Path, tools: &Path) -> Host {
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

fn ledger_host(root: &Path, run: &Path) -> Host {
    Host {
        cargo_slot: Default::default(),
        fixture_build: Default::default(),
        lab: Default::default(),
        repo: root.into(),
        run_id: "run-fixture".into(),
        cwd: root.into(),
        reviews: run.join("reviews"),
        record_path: run.join("record.json"),
        base_ref: "refs/heads/main".into(),
        merge_other: None,
        tool_path: std::env::var("PATH").unwrap(),
        effort: crate::native_writer_host::WRITER_EFFORT.into(),
        state: root.into(),
        brief: "brief".into(),
        push_ref: None,
        fast_checks_stand_in: None,
        reviews_started: 0,
        review_override: None,
        review_cli: vec!["false".into()],
        python_src: None,
    }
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
    git(&dir, &["commit", "-qm", "writer turn"]);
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

fn fixture() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    test_seam::disk_samples([]);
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

include!("native_batch_steps_lifecycle_tests.rs");
