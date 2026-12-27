use std::{fs, path::Path, process::Output};

pub(super) const COMPONENT: &str = r#"
[[setup_component]]
name = "telemetry"
selector = { platform = "linux", roles = ["keeper"] }
[setup_component.kind]
type = "telemetry"
"#;

pub(super) const SYSTEMCTL_CASE: &str = r#"  list-units)
    if [ -f "$HOME/fail-telemetry-rollout" ]; then
      rm "$HOME/fail-telemetry-rollout"
      grep -q 'PLANGRAPH_THROUGHPUT_REPO="fixture/repo"' "$HOME/.config/plangraph/throughput.env" || exit 8
      cd "$HOME/repo" || exit 8
      PLANGRAPH_LANDING_DB="$HOME/landing.sqlite3" PLANGRAPH_THROUGHPUT_FORMER_REPO=Former/Repo \
        "$HOME/.local/bin/plangraph" throughput tick fixture/repo fixture main keeper.json \
        > "$HOME/tick-during-rollout"
      exit 7
    fi ;;
  is-active)"#;

/// Exercise the keeper install and inject a failure after settings refresh.
pub(super) fn verify(
    home: &Path,
    repo: &Path,
    tools: &Path,
    config: &Path,
    git: impl Fn(&[&str]) -> String,
    run: impl Fn(&[&str]) -> Output,
) {
    configure_origin(home, repo, git);
    pg_worker_core::executable_test_support::write_executable(
        tools.join("gh"),
        r#"#!/bin/sh
printf '%s\n' '{"data":{"repository":{"nameWithOwner":"Fixture/Repo"}}}'
"#,
    );
    let settings = config.join("throughput.env");
    let weekly = config.join("five-numbers.env");
    let old = "PLANGRAPH_THROUGHPUT_REPO=Former/Repo\n";
    fs::write(&settings, old).unwrap();
    let db = rusqlite::Connection::open(home.join("landing.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TABLE landing(repo,landed_sha,train,parts,build_started_at,landed_at,
             PRIMARY KEY(repo,landed_sha));
         INSERT INTO landing VALUES('Former/Repo','sha','train','[]',NULL,NULL);",
    )
    .unwrap();
    fs::write(home.join("fail-telemetry-rollout"), "").unwrap();
    let refused = run(&[]);
    assert!(!refused.status.success(), "{refused:?}");
    let during = fs::read_to_string(home.join("tick-during-rollout")).unwrap();
    assert!(
        during.contains("release rollback journal is active"),
        "{during}"
    );
    assert_eq!(fs::read_to_string(&settings).unwrap(), old);
    assert!(!weekly.exists());
    assert_eq!(
        db.query_row("SELECT repo FROM landing", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "Former/Repo"
    );
    let refreshed = run(&[]);
    assert!(refreshed.status.success(), "{refreshed:?}");
    let text = fs::read_to_string(&settings).unwrap();
    assert!(text.contains("PLANGRAPH_THROUGHPUT_REPO=\"fixture/repo\""));
    assert!(text.contains("PLANGRAPH_THROUGHPUT_RUNS="));
    assert!(fs::read_to_string(&weekly)
        .unwrap()
        .contains("PLANGRAPH_WEEKLY_EVIDENCE_DIR="));
    fs::write(&settings, [0xff]).unwrap();
    let unchanged = run(&[]);
    assert!(unchanged.status.success(), "{unchanged:?}");
    assert_eq!(fs::read(&settings).unwrap(), [0xff]);

    fs::write(&settings, old).unwrap();
    fs::remove_file(&weekly).unwrap();
    fs::create_dir(&weekly).unwrap();
    let refused = run(&[]);
    assert!(!refused.status.success(), "{refused:?}");
    assert!(String::from_utf8_lossy(&refused.stderr)
        .contains("five-numbers.env unreadable-or-unwritable"));
    assert_eq!(fs::read_to_string(settings).unwrap(), old);
}

/// Give the release fixture a checkout from which telemetry can discover repository defaults.
pub(super) fn configure_origin(home: &Path, repo: &Path, git: impl Fn(&[&str]) -> String) {
    git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/fixture/repo.git",
    ]);
    fs::create_dir(home.join("code")).unwrap();
    std::os::unix::fs::symlink(repo, home.join("code/plangraph")).unwrap();
}
