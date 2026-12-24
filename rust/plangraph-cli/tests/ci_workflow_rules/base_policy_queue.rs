//! The program of the queue entry ahead: when a stacked merge run takes it, and every reason it compiles.
use super::super::bindings::{commit, git, write};
use super::super::{json, Value};
use super::{hand_over, root, wiring, Fixture, Outcome, BASE_SOURCE, FORGED, HELPER};
use pg_worker_core::ci_base_policy::{
    ARCHIVE, BUILD_STEP, HAND_OVER_STEP, RUN_ARTIFACT, SELECT_JOB, WORKFLOW,
};
use pg_worker_core::executable_test_support::write_ready_script;
use std::fs;
use std::io::Write as _;

/// No push run has published; the entry ahead is merge-group run 7 with artifact 31.
const GH: &str = r#"#!/bin/sh
[ -n "${FIXTURE:-}" ] || exit 0
echo "$*" >> "$FIXTURE/calls"
[ "$1" = api ] || exit 1
case "$2" in
  "repos/owner/name/actions/workflows/tests.yml/runs?event=push&branch=main&head_sha=$BASE_SHA&per_page=20") file=runs ;;
  "repos/owner/name/actions/workflows/tests.yml/runs?event=merge_group&head_sha=$BASE_SHA&per_page=20") file=queue_runs ;;
  "repos/owner/name/actions/runs/7/jobs?filter=latest&per_page=100") file=queue_jobs ;;
  "repos/owner/name/actions/runs/7/artifacts?name=ci-policy-run&per_page=100") file=queue_artifacts ;;
  "repos/owner/name/actions/artifacts/31/zip") exec cat "$FIXTURE/artifacts/31.zip" ;;
  *) exit 1 ;;
esac
exec jq -r "$4" "$FIXTURE/$file.json"
"#;
const PROGRAM: &str = "#!/bin/sh\n: program of the entry ahead\n";
/// A change of the entry ahead that no listed path covers.
const UNLISTED: (&str, &str) = ("rust/plangraph-cli/src/doctor.rs", "fn doctor() {}\n");

/// A queue with one entry ahead: `entry_base` <- `queue_base` (the entry's merge commit) <- this run.
struct Stack {
    fixture: Fixture,
    entry_base: String,
    queue_base: String,
}

/// What GitHub says about the entry ahead (`run`, its select `job`, its `artifacts`), and the zip.
#[derive(Clone)]
struct Records {
    said: Value,
    zip: Option<Vec<u8>>,
}

/// An artifact as GitHub serves it: a zip with one stored file.
fn zipped(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer.start_file(name, stored).unwrap();
    writer.write_all(bytes).unwrap();
    writer.finish().unwrap().into_inner()
}

impl Stack {
    /// The entry ahead brings `change` onto main as a merge commit; this run stacks on it.
    fn new(change: &[(&str, &str)]) -> Self {
        let mut fixture = Fixture::new();
        fixture.event = "merge_group";
        let repo = fixture.path("repo");
        let entry_base = fixture.base.clone();
        git(&repo, &["checkout", "-q", &entry_base]);
        let request = commit(&repo, change);
        git(&repo, &["checkout", "-q", &entry_base]);
        git(&repo, &["merge", "-q", "--no-ff", "-m", "queue", &request]);
        let queue_base = git(&repo, &["rev-parse", "HEAD"]);
        commit(
            &repo,
            &[(HELPER, FORGED), (super::SOURCE, "built-from-head")],
        );
        write_ready_script(&fixture.path("bin"), "gh", GH);
        Self {
            fixture,
            entry_base,
            queue_base,
        }
    }

    /// Everything in order: the entry's run is still going and its hand-over step has ended.
    fn records(&self) -> Records {
        let staging = self.fixture.path("handed");
        hand_over(&staging, PROGRAM);
        let zip = zipped(ARCHIVE, &fs::read(staging.join(ARCHIVE)).unwrap());
        let branch = format!("gh-readonly-queue/main/pr-4-{}", self.entry_base);
        let said = json!({
            "run": {"id": 7, "repository": {"id": 77}, "head_repository": {"id": 77},
                "path": WORKFLOW, "event": "merge_group", "head_branch": branch,
                "head_sha": self.queue_base, "status": "in_progress"},
            // The two forms of time GitHub writes, with and without an offset.
            "job": {"name": SELECT_JOB, "conclusion": null, "steps": [
                {"name": BUILD_STEP, "conclusion": "success",
                    "started_at": "2026-12-24T10:00:00Z", "completed_at": "2026-12-24T10:00:30Z"},
                {"name": HAND_OVER_STEP, "conclusion": "success",
                    "started_at": "2026-12-24T02:00:31.000-08:00",
                    "completed_at": "2026-12-24T02:00:39.000-08:00"}]},
            "artifacts": [{"id": 31, "name": RUN_ARTIFACT, "expired": false, "digest": null,
                "created_at": "2026-12-24T10:00:31Z", "updated_at": "2026-12-24T10:00:39Z",
                "workflow_run": {"id": 7, "repository_id": 77, "head_repository_id": 77,
                    "head_sha": self.queue_base}}]});
        Records {
            said,
            zip: Some(zip),
        }
    }

    /// Serve `records`, taking the digest of the served zip unless the case set one.
    fn serve(&self, records: &Records) {
        let fixture = &self.fixture;
        let zip = fixture.path("artifacts/31.zip");
        let _ = fs::remove_file(&zip);
        let mut said = records.said.clone();
        if let Some(bytes) = &records.zip {
            write(&zip, bytes);
            if let Some(digest) = said.pointer_mut("/artifacts/0/digest") {
                if digest.is_null() {
                    *digest = json!(format!("sha256:{}", super::sha256(&zip)));
                }
            }
        }
        let runs: Vec<_> = said
            .get("run")
            .filter(|run| !run.is_null())
            .into_iter()
            .collect();
        for (file, value) in [
            ("runs.json", json!({"workflow_runs": []})),
            ("queue_runs.json", json!({"workflow_runs": runs})),
            ("queue_jobs.json", json!({"jobs": [said["job"]]})),
            (
                "queue_artifacts.json",
                json!({"artifacts": said["artifacts"]}),
            ),
        ] {
            write(&fixture.path(file), value.to_string());
        }
    }

    fn step(&self, job: &str) -> Outcome {
        self.fixture.step(job, &self.queue_base, "")
    }
}

/// How often the step asked for the entry ahead.
fn queue_queries(outcome: &Outcome) -> usize {
    outcome.calls.matches("event=merge_group").count()
}

/// The stacked run takes the program without a build, and hands it on to the next entry and its gate.
#[test]
fn a_stacked_merge_run_takes_the_program_of_the_entry_ahead() {
    let stack = Stack::new(&[UNLISTED]);
    stack.serve(&stack.records());
    for job in ["select", "ci-gate"] {
        let outcome = stack.step(job);
        outcome.assert_fetched(PROGRAM.as_bytes());
        let line = format!(
            "Base CI policy binary: handed on by the queue entry ahead, run 7, for its base {}",
            stack.entry_base
        );
        assert!(outcome.log.contains(&line), "{job}: {}", outcome.log);
        if job == "select" {
            wiring::assert_handed_over(&outcome.outputs, PROGRAM.as_bytes());
        }
    }
}

/// An entry ahead that changes what the program is built from leads to a compile, asked of git alone.
#[test]
fn an_entry_ahead_that_changes_the_program_is_compiled_over() {
    let helper = fs::read_to_string(root().join(HELPER)).unwrap() + "// changed\n";
    for (path, text) in [
        ("rust/plangraph-cli/src/ci_select/selection.rs", "//\n"),
        ("rust/plangraph-cli/src/ci_select/gate.rs", "//\n"),
        ("rust/worker-core/src/ci_docs_only.rs", "//\n"),
        ("rust/plangraph-cli/src/runner/queue.rs", "//\n"),
        (HELPER, helper.as_str()),
        (WORKFLOW, "name: tests\n"),
        ("rust/plangraph-cli/build.rs", "fn main() {}\n"),
        ("rust/Cargo.lock", "version = 4\n"),
        ("rust/worker-core/Cargo.toml", "[package]\n"),
        ("rust-toolchain.toml", "[toolchain]\n"),
        ("rust/.cargo/config.toml", "[build]\n"),
    ] {
        let stack = Stack::new(&[(path, text)]);
        stack.serve(&stack.records());
        let outcome = stack.step("select");
        outcome.assert_compiled(path);
        let reason = format!("the entry ahead changes {path}, which the program is built from");
        assert!(outcome.log.contains(&reason), "{path}: {}", outcome.log);
        assert_eq!(queue_queries(&outcome), 0, "{path}: {}", outcome.calls);
    }
}

/// A missing, expired, unfinished or wrong artifact is asked for once and compiled over.
#[test]
fn every_missing_or_wrong_artifact_is_compiled_over_after_one_attempt() {
    let stack = Stack::new(&[UNLISTED]);
    let records = stack.records();
    let other = json!(stack.entry_base);
    let elsewhere = json!(format!("gh-readonly-queue/main/pr-4-{}", stack.queue_base));
    let twice = json!([records.said["artifacts"][0], records.said["artifacts"][0]]);
    let zeros = json!(format!("sha256:{}", "0".repeat(64)));
    let wrong = [
        ("another repository", "/run/repository/id", json!(78)),
        (
            "another head repository",
            "/run/head_repository/id",
            json!(78),
        ),
        ("another workflow", "/run/path", json!("x.yml")),
        ("wrong event", "/run/event", json!("pull_request")),
        ("not a queue ref", "/run/head_branch", json!("main")),
        (
            "a queue ref for another base",
            "/run/head_branch",
            elsewhere,
        ),
        ("wrong commit", "/run/head_sha", other.clone()),
        ("no merge-group run", "/run", Value::Null),
        ("no select job", "/job/name", json!("other")),
        ("build failed", "/job/steps/0/conclusion", json!("failure")),
        (
            "hand-over failed",
            "/job/steps/1/conclusion",
            json!("failure"),
        ),
        ("still uploading", "/job/steps/1/completed_at", Value::Null),
        (
            "unreadable step time",
            "/job/steps/1/started_at",
            json!("today"),
        ),
        ("missing artifact", "/artifacts", json!([])),
        ("two artifacts", "/artifacts", twice),
        ("another name", "/artifacts/0/name", json!("other")),
        ("expired", "/artifacts/0/expired", json!(true)),
        ("another run", "/artifacts/0/workflow_run/id", json!(8)),
        (
            "other repository",
            "/artifacts/0/workflow_run/repository_id",
            json!(78),
        ),
        (
            "a fork",
            "/artifacts/0/workflow_run/head_repository_id",
            json!(78),
        ),
        ("other commit", "/artifacts/0/workflow_run/head_sha", other),
        (
            "uploaded before",
            "/artifacts/0/created_at",
            json!("2026-12-24T10:00:29Z"),
        ),
        (
            "replaced after",
            "/artifacts/0/created_at",
            json!("2026-12-24T10:00:40Z"),
        ),
        (
            "finished after",
            "/artifacts/0/updated_at",
            json!("2026-12-24T10:00:40Z"),
        ),
        ("unreadable time", "/artifacts/0/created_at", json!("soon")),
        ("wrong digest", "/artifacts/0/digest", zeros),
        ("no digest", "/artifacts/0/digest", json!("")),
    ];
    let mut cases: Vec<(&str, Records)> = wrong
        .into_iter()
        .map(|(case, at, value)| {
            let mut changed = records.clone();
            *changed.said.pointer_mut(at).expect(at) = value;
            (case, changed)
        })
        .collect();
    for (case, zip) in [
        ("download fails", None),
        ("no program in the artifact", Some(zipped("other", b"x"))),
        ("not a zip", Some(b"not a zip".to_vec())),
    ] {
        let mut said = records.said.clone();
        // A recorded digest, so the case reaches the download.
        if zip.is_none() {
            said["artifacts"][0]["digest"] = json!(format!("sha256:{}", "0".repeat(64)));
        }
        cases.push((case, Records { said, zip }));
    }
    for (case, records) in cases {
        stack.serve(&records);
        let outcome = stack.step("select");
        outcome.assert_compiled(case);
        let log = &outcome.log;
        assert!(log.contains("the queue entry ahead: "), "{case}: {log}");
        assert_eq!(queue_queries(&outcome), 1, "{case}: {}", outcome.calls);
        let downloads = outcome.calls.matches("/zip").count();
        assert!(downloads <= 1, "{case}: {}", outcome.calls);
        if case == "download fails" {
            assert!(log.contains("artifact 31 is unavailable"), "{log}");
        }
    }
}

/// A pull request run, and a base that is no queue commit, never ask for an entry ahead.
#[test]
fn only_a_merge_run_on_a_queue_commit_asks_for_the_entry_ahead() {
    let mut stack = Stack::new(&[UNLISTED]);
    stack.serve(&stack.records());
    stack.fixture.event = "pull_request";
    let outcome = stack.step("select");
    outcome.assert_compiled("pull request");
    assert_eq!(queue_queries(&outcome), 0, "{}", outcome.calls);

    stack.fixture.event = "merge_group";
    let plain = stack.entry_base.clone();
    let outcome = stack.fixture.step("select", &plain, "");
    assert!(
        outcome.log.contains("is no merge commit of the queue"),
        "{}",
        outcome.log
    );
    assert_eq!(queue_queries(&outcome), 0, "{}", outcome.calls);
    assert!(fs::read(&outcome.policy)
        .map(|binary| super::names(&binary, BASE_SOURCE))
        .unwrap());
}
