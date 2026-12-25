//! Recorded answers: no test calls GitHub.
use std::collections::BTreeMap;
use std::io::Write;

use pg_telemetry::github_ingest::Source;
use serde_json::{json, Value};

/// When the recorded refreshes happen.
pub const NOW: &str = "2026-03-10T00:00:00Z";

#[derive(Default)]
pub struct Recorded {
    answers: BTreeMap<String, Value>,
    archives: BTreeMap<u64, Vec<u8>>,
    pub calls: Vec<String>,
}

impl Recorded {
    pub fn answer(&mut self, endpoint: &str, value: Value) -> &mut Self {
        self.answers.insert(endpoint.into(), value);
        self
    }

    pub fn forget(&mut self, endpoint: &str) {
        self.answers.remove(endpoint).expect("a recorded endpoint");
    }

    /// The run listing, and per run its attempts with their jobs.
    pub fn runs(&mut self, since: &str, rows: &[Value]) -> &mut Self {
        self.window(since, NOW, rows.len(), rows)
    }

    /// One window of the run listing, which states `total` rows.
    pub fn window(&mut self, from: &str, to: &str, total: usize, rows: &[Value]) -> &mut Self {
        let endpoint = format!("actions/runs?per_page=100&created={from}..{to}&page=1");
        self.answer(
            &endpoint,
            json!({"total_count": total, "workflow_runs": rows}),
        )
    }

    pub fn attempt(&mut self, row: Value, jobs: &[Value]) -> &mut Self {
        let (run, number) = (
            row["id"].as_u64().unwrap(),
            row["run_attempt"].as_u64().unwrap(),
        );
        self.answer(&pg_github_read::attempt(run, number), row);
        self.answer(
            &format!("{}&page=1", pg_github_read::attempt_jobs(run, number)),
            json!({"total_count": jobs.len(), "jobs": jobs}),
        );
        self.artifacts(run, &[])
    }

    pub fn artifacts(&mut self, run: u64, rows: &[Value]) -> &mut Self {
        let endpoint = format!("actions/runs/{run}/artifacts?per_page=100&page=1");
        self.answer(
            &endpoint,
            json!({"total_count": rows.len(), "artifacts": rows}),
        )
    }

    pub fn selection(&mut self, run: u64, number: u64, id: u64, body: &str) -> &mut Self {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("selection.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(body.as_bytes()).unwrap();
        self.archives.insert(id, zip.finish().unwrap().into_inner());
        let name = format!("ci-select-attempt-{number}");
        self.artifacts(run, &[json!({"id": id, "name": name, "expired": false})])
    }
}

impl Source for Recorded {
    fn page(&mut self, endpoint: &str) -> Result<Value, String> {
        self.calls.push(endpoint.into());
        self.answers
            .get(endpoint)
            .cloned()
            .ok_or_else(|| format!("unreadable {endpoint}"))
    }

    fn all(&mut self, endpoint: &str) -> Result<Vec<Value>, String> {
        let value = self.page(endpoint)?;
        value.as_array().cloned().ok_or_else(|| "not a list".into())
    }

    fn archive(&mut self, artifact: u64) -> Result<Vec<u8>, String> {
        self.archives
            .get(&artifact)
            .cloned()
            .ok_or_else(|| "unreadable artifact".into())
    }
}

pub fn pull(number: u64, head: &str, updated: &str) -> Value {
    json!({
        "number": number, "state": "open", "draft": false,
        "base": {"ref": "main"}, "head": {"ref": "topic", "sha": head},
        "merge_commit_sha": null, "created_at": "2026-03-01T00:00:00Z", "updated_at": updated,
        "closed_at": null, "merged_at": null,
    })
}

pub fn run(id: u64, attempt: u64, head: &str, status: &str, conclusion: Option<&str>) -> Value {
    json!({
        "id": id, "run_attempt": attempt, "path": ".github/workflows/tests.yml",
        "event": "pull_request", "head_sha": head, "head_branch": "topic", "status": status,
        "conclusion": conclusion, "created_at": "2026-03-02T00:00:00Z",
        "run_started_at": "2026-03-02T00:00:00Z", "updated_at": "2026-03-02T01:00:00Z",
    })
}

pub fn job(id: u64, conclusion: Option<&str>, completed: Option<&str>) -> Value {
    json!({
        "id": id, "name": "suite",
        "status": if completed.is_some() { "completed" } else { "in_progress" },
        "conclusion": conclusion,
        "started_at": "2026-03-02T00:00:00Z", "completed_at": completed,
    })
}
