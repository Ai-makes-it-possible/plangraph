use super::*;
use serde_json::json;

struct Forge {
    rows: Vec<Value>,
    statuses: Vec<Value>,
}

impl Github for Forge {
    fn value(&mut self, endpoint: &str) -> Result<Value, String> {
        assert!(endpoint.contains("branch=main"));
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
        statuses: vec![json!({
            "context": "ci-main-coverage", "state": "success", "creator": {"id": 41898282},
            "description": "full run 2 attempt 1"
        })],
    };
    let contains = |base: &str, head: &str| Ok(base == head || (base == red && head == tip));
    for candidate in [&red, &tip] {
        let verdict = unresolved(&mut forge, "example/repo", candidate, None, contains).unwrap();
        assert_eq!(verdict.unwrap().run, 1);
    }
    forge.statuses[0]["description"] = json!("full run 2 attempt 1 suites v1:py,pg,rust,worker,spike,web,ui,help,pfix,lint,cross,test,guard,win,wcore");
    assert!(unresolved(&mut forge, "example/repo", &tip, None, contains)
        .unwrap()
        .is_none());
    assert!(unresolved(&mut forge, "example/repo", &red, None, contains)
        .unwrap()
        .is_some());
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
    fs::create_dir(repo.path().join("capabilities.d")).unwrap();
    fs::write(repo.path().join(CAPABILITY), "# fixture").unwrap();
    git(&["add", CAPABILITY]);
    git(&["commit", "-qm", "enable baseline"]);
    let head = git(&["rev-parse", "HEAD"]);
    let mut forge = Forge {
        rows: vec![row(1, "schedule", &head, "failure")],
        statuses: vec![],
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
    let hold = fs::read_to_string(&marker_path).unwrap();
    let audit = shared.path().join(format!("{head}.clear-fixture.json"));
    fs::write(
        &audit,
        json!({"head": head, "full_ci_hold": hold, "reason": "D-0001 fixture"}).to_string(),
    )
    .unwrap();
    fs::remove_file(&marker_path).unwrap();
    assert!(gate(&mut forge, false).is_ok());
    forge.rows[0]["run_attempt"] = json!(2);
    assert!(gate(&mut forge, false).unwrap_err().contains("attempt 2"));
}
