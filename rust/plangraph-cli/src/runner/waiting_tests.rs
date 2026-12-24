//! `runner waiting` over stored answers of GitHub.
use super::waiting::{collect, Read, Report};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// 2026-01-01T02:00:00Z.
pub(crate) const NOW: i64 = 1_767_232_800;

/// Stored answers of one organisation, keyed by endpoint without its query.
pub(crate) struct Stored {
    pub rest: BTreeMap<String, Value>,
    pub files: BTreeMap<String, Vec<(String, String)>>,
}

/// A listing answer with its stated size.
pub(crate) fn page(field: &str, rows: Value) -> Value {
    let total = rows.as_array().map_or(0, Vec::len);
    json!({"total_count": total, field: rows})
}

impl Stored {
    /// The repositories `example-org/<name>`, each with no workflow, run, runner or variable.
    pub(crate) fn new(names: &[&str]) -> Self {
        let mut stored = Self {
            rest: BTreeMap::new(),
            files: BTreeMap::new(),
        };
        let repositories: Vec<Value> = names
            .iter()
            .map(|name| {
                json!({"full_name": format!("example-org/{name}"), "archived": false,
                    "owner": {"login": "example-org", "type": "Organization"}})
            })
            .collect();
        stored.rest.insert("user/repos".into(), json!(repositories));
        stored.set("orgs/example-org/actions/runners", "runners", json!([]));
        for name in names {
            for (endpoint, field) in [
                ("workflows", "workflows"),
                ("runs?status=queued", "workflow_runs"),
                ("runs?status=in_progress", "workflow_runs"),
                ("runners", "runners"),
                ("variables", "variables"),
                ("organization-variables", "variables"),
            ] {
                stored.set(&actions(name, endpoint), field, json!([]));
            }
        }
        stored
    }

    pub(crate) fn set(&mut self, endpoint: &str, field: &str, rows: Value) {
        self.rest.insert(endpoint.into(), page(field, rows));
    }

    /// One active workflow file of a repository.
    pub(crate) fn workflow(&mut self, repo: &str, file: &str, source: &str) {
        let files = self.files.entry(repo.into()).or_default();
        files.push((file.into(), source.into()));
        let rows: Vec<Value> = files
            .iter()
            .enumerate()
            .map(|(id, (file, _))| {
                json!({"id": id, "state": "active", "path": format!(".github/workflows/{file}")})
            })
            .collect();
        self.set(&actions(repo, "workflows"), "workflows", json!(rows));
    }

    /// One queued run of `ci.yml` whose one queued job was created at `created`.
    pub(crate) fn queued(&mut self, repo: &str, label: &str, created: &str) {
        self.set(
            &actions(repo, "runs?status=queued"),
            "workflow_runs",
            json!([{"id": 7, "path": ".github/workflows/ci.yml"}]),
        );
        self.set(
            &actions(repo, "runs/7/jobs"),
            "jobs",
            json!([{"id": 9, "status": "queued", "created_at": created, "labels": [label]}]),
        );
    }

    pub(crate) fn lines(&self) -> (Vec<String>, i32) {
        let report: Report = collect(self, &["example-org".into()], NOW);
        (report.lines(), report.code())
    }
}

pub(crate) fn actions(repo: &str, rest: &str) -> String {
    format!("repos/example-org/{repo}/actions/{rest}")
}

/// A listed online runner with these labels.
fn runner(id: u64, labels: &[&str]) -> Value {
    let labels: Vec<Value> = labels.iter().map(|name| json!({"name": name})).collect();
    json!({"id": id, "status": "online", "labels": labels})
}

impl Read for Stored {
    fn rest(&self, endpoint: &str) -> Result<String, String> {
        let without_page = endpoint
            .split("&per_page")
            .next()
            .and_then(|text| text.split("?per_page").next())
            .and_then(|text| text.split("?filter").next())
            .unwrap_or(endpoint);
        let key = if endpoint.starts_with("user/repos") {
            "user/repos"
        } else {
            without_page
        };
        self.rest
            .get(key)
            .map(Value::to_string)
            .ok_or_else(|| "gh request failed (details suppressed)".into())
    }

    fn workflows(&self, _owner: &str, name: &str) -> Result<String, String> {
        let entries: Vec<Value> = self
            .files
            .get(name)
            .into_iter()
            .flatten()
            .map(|(file, text)| json!({"name": file, "object": {"text": text}}))
            .collect();
        Ok(json!({"data": {"repository": {"object": {"entries": entries}}}}).to_string())
    }
}

fn job(runs_on: &str) -> String {
    format!("on: push\njobs:\n  build:\n    runs-on: {runs_on}\n    steps: []\n")
}

#[test]
fn a_queued_run_without_a_runner_is_one_line_and_exit_1() {
    let mut github = Stored::new(&["site"]);
    github.workflow("site", "ci.yml", &job("fleet-ci"));
    github.queued("site", "fleet-ci", "2026-01-01T00:30:00Z");
    assert_eq!(
        github.lines(),
        (vec!["example-org/site ci.yml fleet-ci 90m".to_owned()], 1)
    );
}

#[test]
fn an_online_runner_and_a_short_queue_are_exit_0() {
    let mut github = Stored::new(&["site"]);
    github.workflow("site", "ci.yml", &job("[self-hosted, Fleet-CI]"));
    github.set(
        &actions("site", "runners"),
        "runners",
        json!([runner(1, &["self-hosted", "fleet-ci", "linux"])]),
    );
    github.queued("site", "fleet-ci", "2026-01-01T01:50:00Z");
    assert_eq!(github.lines(), (Vec::new(), 0));
}

#[test]
fn a_switched_off_label_is_no_case_and_an_unresolved_one_is_unknown() {
    let mut github = Stored::new(&["site"]);
    let switched = "${{ vars.SELF_HOSTED == '1' && vars.RUNNER_LABELS != '' && \
        (github.event_name != 'pull_request' || github.actor != 'x') && \
        fromJSON(vars.RUNNER_LABELS) || 'ubuntu-24.04' }}";
    github.workflow("site", "switched.yml", &job(switched));
    github.workflow(
        "site",
        "skipped.yml",
        "on: push\njobs:\n  build:\n    if: vars.SELF_HOSTED == '1'\n    runs-on: fleet-ci\n",
    );
    github.set(
        &actions("site", "variables"),
        "variables",
        json!([{"name": "SELF_HOSTED", "value": "0"},
            {"name": "RUNNER_LABELS", "value": "[\"self-hosted\",\"fleet-ci\"]"}]),
    );
    assert_eq!(github.lines(), (Vec::new(), 0));
    github.workflow(
        "site",
        "canary.yml",
        &job("${{ needs.pick.outputs.label }}"),
    );
    assert_eq!(
        github.lines(),
        (
            vec![
                "example-org/site canary.yml unknown -".to_owned(),
                "unknown: 1".to_owned()
            ],
            0
        )
    );
    // The same label counts once the switch is on.
    github.set(
        &actions("site", "variables"),
        "variables",
        json!([{"name": "SELF_HOSTED", "value": "1"},
            {"name": "RUNNER_LABELS", "value": "[\"self-hosted\",\"fleet-ci\"]"}]),
    );
    let (lines, code) = github.lines();
    assert_eq!(code, 1);
    assert_eq!(
        &lines[..2],
        [
            "example-org/site skipped.yml fleet-ci -",
            "example-org/site switched.yml self-hosted,fleet-ci -"
        ]
    );
}

#[test]
fn an_unreadable_answer_is_exit_2_with_the_repository() {
    let mut github = Stored::new(&["app", "site"]);
    github.rest.remove(&actions("app", "runs?status=queued"));
    github.workflow("site", "ci.yml", &job("fleet-ci"));
    let (lines, code) = github.lines();
    assert_eq!(code, 2);
    assert_eq!(
        lines,
        [
            "example-org/site ci.yml fleet-ci -",
            "cannot read example-org/app: gh request failed (details suppressed)"
        ]
    );
    // A workflow file that cannot be read hides no waiting job of its repository.
    let mut github = Stored::new(&["site"]);
    github.workflow("site", "broken.yml", "jobs: [");
    github.queued("site", "fleet-ci", "2026-01-01T00:30:00Z");
    let (lines, code) = github.lines();
    assert_eq!(code, 2);
    assert_eq!(lines[0], "example-org/site ci.yml fleet-ci 90m");
    // A listing that states more rows than it holds is not read either.
    let mut github = Stored::new(&["site"]);
    github.rest.insert(
        actions("site", "runs?status=queued"),
        json!({"total_count": 2, "workflow_runs": []}),
    );
    assert_eq!(github.lines().1, 2);
    let none: Report = collect(&Stored::new(&["site"]), &[], NOW);
    assert_eq!(none.code(), 2);
    let other: Report = collect(&Stored::new(&["site"]), &["example-other".into()], NOW);
    assert_eq!(other.code(), 2);
}

#[test]
fn an_idle_workflow_without_a_runner_in_its_group_is_one_line() {
    let mut github = Stored::new(&["site"]);
    github.workflow(
        "site",
        "release.yml",
        &job("{group: release, labels: [fleet-ci]}"),
    );
    github.set(
        "orgs/example-org/actions/runner-groups",
        "runner_groups",
        json!([{"id": 3, "name": "release"}]),
    );
    github.set(
        "orgs/example-org/actions/runner-groups/3/runners",
        "runners",
        json!([runner(1, &["self-hosted"])]),
    );
    github.set(
        &actions("site", "runners"),
        "runners",
        json!([runner(2, &["self-hosted", "fleet-ci"])]),
    );
    assert_eq!(
        github.lines(),
        (
            vec!["example-org/site release.yml fleet-ci -".to_owned()],
            1
        )
    );
}
