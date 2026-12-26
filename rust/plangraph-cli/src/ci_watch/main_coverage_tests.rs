use super::super::{scan, Github, Result, Task};
use serde_json::{json, Value};
use std::collections::BTreeMap;

struct Fixture;

impl Github for Fixture {
    fn page(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>> {
        assert!(endpoint.ends_with("&branch=main"));
        assert_eq!(field, Some("workflow_runs"));
        Ok(vec![json!({
            "id": 901, "run_attempt": 1, "event": "schedule", "status": "completed",
            "display_title": "Main full coverage", "head_branch": "main",
            "head_sha": "a".repeat(40), "conclusion": "failure", "path": ".github/workflows/tests.yml",
            "repository": {"id": 7, "full_name": "example/repo"},
            "head_repository": {"id": 7, "full_name": "example/repo"}
        })])
    }

    fn pages(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>> {
        if endpoint == "pulls?state=open&per_page=100" {
            return Ok(vec![]);
        }
        assert_eq!(endpoint, "actions/runs/901/attempts/1/jobs?per_page=100");
        assert_eq!(field, Some("jobs"));
        Ok(vec![
            json!({"id":1, "name":"Python", "conclusion":"failure"}),
            json!({"id":2, "name":"Rust on Windows", "conclusion":"timed_out"}),
        ])
    }

    fn log(&mut self, job: u64) -> Result<String> {
        Ok(match job {
            1 => "FAILED tests/test_one.py::test_one",
            2 => "test example::test_two ... FAILED",
            _ => panic!("unexpected job {job}"),
        }
        .into())
    }

    fn rerun(&mut self, _: u64) -> Result<()> {
        panic!("scan must file one combined incident")
    }
}

/// One incident carries the failure names from every job, even when the scan repeats.
#[test]
fn red_baseline_files_one_incident_with_all_failing_tests() {
    let root = tempfile::tempdir().unwrap();
    let mut created: Vec<Task> = Vec::new();
    for _ in 0..2 {
        scan(
            &mut Fixture,
            "example/repo",
            root.path(),
            &BTreeMap::new(),
            false,
            |task| {
                created.push(task.clone());
                Ok(true)
            },
        )
        .unwrap();
    }
    assert_eq!(created.len(), 1);
    assert_eq!(
        super::super::load_tasks(&root.path().join("tasks.jsonl"))
            .unwrap()
            .len(),
        1
    );
    assert!(created[0].excerpt.contains("tests/test_one.py::test_one"));
    assert!(created[0].excerpt.contains("example::test_two"));
}
