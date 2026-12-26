use super::*;

/// A red full run stops activation, a verified rerun removes the existing hold, and an
/// already receipted host can still reach readback when a later full run goes red.
#[test]
fn full_ci_hold_blocks_activation_and_recovers_in_a_rollout_cycle() {
    let mut fixture = Fixture::new();
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.tip]);
    let path = ".github/workflows/tests.yml";
    fs::create_dir_all(fixture.repo.join(".github/workflows")).unwrap();
    fs::write(fixture.repo.join(path), "run-name: 'Main full coverage'").unwrap();
    Fixture::git_at(&fixture.repo, &["add", path]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "enable full main baseline",
        ],
    );
    fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
    Fixture::git_at(&fixture.repo, &["push", "-q", "origin", "main"]);
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);

    let row = |attempt, conclusion| {
        json!({
            "id": 42, "run_attempt": attempt, "run_started_at": format!("2026-12-26T0{attempt}:00:00Z"),
            "event": "schedule", "status": "completed", "conclusion": conclusion,
            "display_title": "Main full coverage", "head_branch": "main",
            "head_sha": fixture.tip, "path": ".github/workflows/tests.yml",
            "repository": {"id": 7, "full_name": "example/fixture"},
            "head_repository": {"id": 7, "full_name": "example/fixture"}
        })
    };
    let write_runs = |row: Value| {
        fs::write(
            fixture.home.join("runs"),
            json!({"workflow_runs":[row],"total_count":1}).to_string(),
        )
        .unwrap();
    };
    write_runs(row(1, "failure"));
    let gh = fixture.tools.join("gh");
    let original = fs::read_to_string(&gh).unwrap();
    write_executable(
        &gh,
        original.replace(
            "case \"$*\" in",
            r#"case "$*" in
  *'branch=main&event=schedule'*) cat "$HOME/runs" ;;
  *'branch=main&event=workflow_dispatch'*) printf '{"workflow_runs":[],"total_count":0}\n' ;;
  *'/statuses?per_page=100'*) cat "$HOME/statuses" ;;
"#,
        ),
    );
    let state = fixture.shared.join("example~fixture");
    fs::create_dir_all(&state).unwrap();
    let marker = state.join(&fixture.tip).with_extension("held");
    fixture.checks(Some("success"));
    let held = fixture.run();
    assert!(!held.status.success(), "{held:?}");
    assert!(String::from_utf8_lossy(&held.stderr).contains("full CI run 42 attempt 1"));
    assert!(marker.exists());
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.base
    );

    write_runs(row(2, "success"));
    fs::write(fixture.home.join("statuses"), json!([{
        "context": "ci-main-coverage", "state": "success", "creator": {"id": 41898282},
        "description": "full run 42 attempt 2 suites v1:py,pg,rust,worker,spike,web,ui,help,pfix,lint,cross,test,guard,win,wcore"
    }]).to_string()).unwrap();
    // Stop the cycle after the CI preflight so the test does not need an installed release.
    fixture.checks(None);
    let recovered = fixture.run();
    assert!(recovered.status.success(), "{recovered:?}");
    assert!(!marker.exists());

    write_runs(row(1, "failure"));
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.tip]);
    fs::write(
        state.join(format!("{}.first.good", fixture.tip)),
        &fixture.tip,
    )
    .unwrap();
    fixture.checks(Some("failure"));
    let installed = fixture.command(&[
        "host-sync",
        "run",
        "--dry-run",
        fixture.config.to_str().unwrap(),
    ]);
    assert!(installed.status.success(), "{installed:?}");
    assert!(!marker.exists());
    let preview = String::from_utf8_lossy(&installed.stdout);
    assert!(preview.contains("invalidate-receipt"), "{preview}");
}
