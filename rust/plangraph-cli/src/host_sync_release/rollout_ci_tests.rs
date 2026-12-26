use super::*;
use serde_json::json;

struct Forge {
    rows: Vec<Value>,
    statuses: Vec<Value>,
    history: BTreeMap<String, Value>,
}

impl Github for Forge {
    fn value(&mut self, endpoint: &str) -> Result<Value, String> {
        if let Some(row) = self.history.get(endpoint) {
            return Ok(row.clone());
        }
        assert!(endpoint.contains("branch=main"), "{endpoint}");
        let rows: Vec<_> = self
            .rows
            .iter()
            .filter(|row| endpoint.contains(&format!("event={}&", row["event"].as_str().unwrap())))
            .collect();
        Ok(json!({"total_count": rows.len(), "workflow_runs": rows}))
    }

    fn page(&mut self, endpoint: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        assert!(endpoint.starts_with("commits/"));
        assert!(endpoint.ends_with("/statuses?per_page=100"));
        Ok(self.statuses.clone())
    }

    fn pages(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        panic!("unexpected pagination")
    }

    fn log(&mut self, _: u64) -> Result<String, String> {
        panic!("rollout must use workflow results")
    }

    fn rerun(&mut self, _: u64) -> Result<(), String> {
        panic!("rollout must leave the run alone")
    }
}

/// Describe a run of the tests workflow in the isolated fixture repository.
fn row(id: u64, event: &str, head: &str, conclusion: &str) -> Value {
    json!({
        "id": id, "run_attempt": 1, "run_started_at": format!("2026-12-26T0{id}:00:00Z"),
        "event": event, "status": "completed", "conclusion": conclusion,
        "display_title": "Main full coverage", "head_branch": "main",
        "head_sha": head, "path": ".github/workflows/tests.yml",
        "repository": {"id": 7, "full_name": "example/repo"},
        "head_repository": {"id": 7, "full_name": "example/repo"}
    })
}

/// Red holds both that head and narrowed descendants until a later full green covers them.
#[test]
fn red_full_run_holds_rollout_until_later_full_green() {
    let red = "a".repeat(40);
    let tip = "b".repeat(40);
    let mut forge = Forge {
        rows: vec![
            row(1, "schedule", &red, "failure"),
            row(2, "workflow_dispatch", &tip, "success"),
        ],
        history: BTreeMap::new(),
        statuses: vec![json!({
            "context": "ci-main-coverage", "state": "success", "creator": {"id": 41898282},
            "description": "full run 2 attempt 1"
        })],
    };
    let contains =
        |_: &mut Forge, base: &str, head: &str| Ok(base == head || (base == red && head == tip));
    for candidate in [&red, &tip] {
        let verdict = unresolved(&mut forge, "example/repo", candidate, vec![], contains).unwrap();
        assert_eq!(verdict[0].run, 1);
    }
    forge.statuses[0]["description"] = json!("full run 2 attempt 1 suites v1:py,pg,rust,worker,spike,web,ui,help,pfix,lint,cross,test,guard,win,wcore");
    assert!(
        unresolved(&mut forge, "example/repo", &tip, vec![], contains)
            .unwrap()
            .is_empty()
    );
    assert!(
        !unresolved(&mut forge, "example/repo", &red, vec![], contains)
            .unwrap()
            .is_empty()
    );
}

/// The preflight persists the ordinary hold and accepts only an exception for that failure.
#[test]
fn rollout_records_and_enforces_the_existing_hold_marker() {
    let repo = tempfile::tempdir().unwrap();
    let shared = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let result = pg_worker_core::git_test_support::command(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{args:?}: {result:?}");
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    fs::create_dir_all(repo.path().join(".github/workflows")).unwrap();
    fs::write(repo.path().join(WORKFLOW), "run-name: 'Main full coverage'").unwrap();
    git(&["add", WORKFLOW]);
    git(&["commit", "-qm", "enable baseline"]);
    let head = git(&["rev-parse", "HEAD"]);
    let mut forge = Forge {
        rows: vec![row(1, "schedule", &head, "failure")],
        statuses: vec![],
        history: BTreeMap::new(),
    };
    let marker_path = shared.path().join(&head).with_extension("held");
    let gate =
        |gh: &mut Forge, dry| check(gh, repo.path(), "example/repo", shared.path(), &head, dry);
    assert!(gate(&mut forge, true)
        .unwrap_err()
        .contains("full CI run 1"));
    assert!(!marker_path.exists());
    assert!(gate(&mut forge, false)
        .unwrap_err()
        .contains("full CI run 1"));
    let later = row(2, "workflow_dispatch", &head, "failure");
    forge.rows.push(later);
    assert!(gate(&mut forge, false)
        .unwrap_err()
        .contains("full CI run 2"));
    let hold = fs::read_to_string(&marker_path).unwrap();
    assert!(hold.contains("\"run\":1") && hold.contains("\"run\":2"));
    let config: super::super::Config = serde_json::from_value(json!({
        "repo": repo.path(), "shared_state": shared.path(), "github_repo": "example/repo",
        "host": "fixture", "canary": "fixture", "whoami": ["whoami"], "spawn": ["spawn", "--dry-run"]
    })).unwrap();
    let state = config.shared_dir();
    fs::create_dir(&state).unwrap();
    let real_hold = state.join(&head).with_extension("held");
    fs::rename(marker_path, &real_hold).unwrap();
    let bad = state.join(&head).with_extension("bad");
    fs::write(&bad, "fixture failed probe").unwrap();
    markers::clear(&config, repo.path(), &head, "probe recovered", false).unwrap();
    assert!(!bad.exists());
    assert!(real_hold.exists());
    markers::clear(
        &config,
        repo.path(),
        &head,
        "reviewed both CI failures",
        true,
    )
    .unwrap();
    assert!(!real_hold.exists());
    let gate = |gh: &mut Forge| check(gh, repo.path(), "example/repo", &state, &head, false);
    assert!(gate(&mut forge).is_ok());
    forge.rows.push(row(3, "schedule", &head, "failure"));
    assert!(gate(&mut forge).unwrap_err().contains("full CI run 3"));
    forge.rows.push(row(4, "schedule", &head, "success"));
    forge.statuses.push(receipt(4, 1));
    gate(&mut forge).unwrap();
    assert!(!real_hold.exists());
}

/// Produce the trusted full receipt of the requested attempt.
fn receipt(run: u64, attempt: u64) -> Value {
    json!({
        "context": "ci-main-coverage", "state": "success", "creator": {"id": 41898282},
        "description": format!("full run {run} attempt {attempt} suites v1:py,pg,rust,worker,spike,web,ui,help,pfix,lint,cross,test,guard,win,wcore")
    })
}

/// A running, cancelled or receipt-less rerun leaves its real red attempt in force on descendants.
#[test]
fn rerun_does_not_replace_red_with_an_unverified_latest_attempt() {
    let red = "a".repeat(40);
    let tip = "b".repeat(40);
    let first = row(1, "schedule", &red, "failure");
    let mut latest = row(1, "schedule", &red, "success");
    latest["run_attempt"] = json!(2);
    latest["run_started_at"] = json!("2026-12-26T03:00:00Z");
    let mut forge = Forge {
        rows: vec![latest],
        statuses: vec![],
        history: BTreeMap::from([("actions/runs/1/attempts/1".into(), first.clone())]),
    };
    let contains =
        |_: &mut Forge, base: &str, head: &str| Ok(base == head || (base == red && head == tip));
    let expected = vec![Attempt::read(&first).unwrap()];
    for (status, conclusion) in [
        ("in_progress", Value::Null),
        ("completed", json!("cancelled")),
        ("completed", json!("success")),
    ] {
        forge.rows[0]["status"] = json!(status);
        forge.rows[0]["conclusion"] = conclusion;
        assert_eq!(
            unresolved(&mut forge, "example/repo", &tip, vec![], contains).unwrap(),
            expected
        );
    }
    forge.statuses.push(receipt(1, 2));
    assert!(
        unresolved(&mut forge, "example/repo", &tip, expected, contains)
            .unwrap()
            .is_empty()
    );

    // An in-progress rerun of a green first attempt has no red history.
    forge.rows[0]["status"] = json!("in_progress");
    forge.history.get_mut("actions/runs/1/attempts/1").unwrap()["conclusion"] = json!("success");
    assert!(
        unresolved(&mut forge, "example/repo", &tip, vec![], contains)
            .unwrap()
            .is_empty()
    );
}

/// A run arriving after the local fetch can be compared without changing the preview checkout.
#[test]
fn missing_local_baseline_uses_verified_remote_ancestry() {
    let root = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(root.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    git(&["commit", "--allow-empty", "-qm", "candidate"]);
    let candidate = git(&["rev-parse", "HEAD"]);
    let later = "a".repeat(40);
    let endpoint = format!("compare/{later}...{candidate}");
    let mut forge = Forge {
        rows: vec![],
        statuses: vec![],
        history: BTreeMap::from([(
            endpoint,
            json!({
                "base_commit": {"sha": later}, "merge_base_commit": {"sha": candidate}, "status": "behind"
            }),
        )]),
    };
    assert!(!contains(&mut forge, root.path(), &later, &candidate).unwrap());
}
