use super::{jobs, needs, step_named, steps, workflow};

/// An ordinary PR needs the repository guards even when Rust is unselected or CI reuses a result.
#[test]
fn repository_guards_gate_pull_requests_without_affected_rust() {
    let wf = workflow();
    let jobs = jobs(&wf);
    assert!(needs(&wf, "ci-gate")
        .iter()
        .any(|id| id == "changelog-docs"));
    let guard = &jobs["changelog-docs"];
    assert_eq!(guard["needs"], "select");
    assert_eq!(guard["if"], "${{ !cancelled() && needs.select.outputs.schedule-idle != 'true' && needs.select.result != 'skipped' && (github.event_name == 'pull_request' || needs.select.outputs.duplicate == '') }}");
    let invocation = steps(guard)
        .into_iter()
        .find(|step| {
            step["run"]
                .as_str()
                .is_some_and(|run| run.contains("ci repository-guards"))
        })
        .expect("PR guard job invokes the Rust guard set");
    assert_eq!(invocation["if"], "github.event_name != 'schedule'");
    assert!(invocation["run"]
        .as_str()
        .unwrap()
        .contains("[ \"$GITHUB_EVENT_NAME\" = pull_request ]"));
    let gate = &jobs["ci-gate"];
    let check = step_named(gate, "Gate (jobs added beside the suites)").expect("PR guard verdict");
    assert_eq!(check["if"], jobs["select"]["if"]);
    assert_eq!(check["env"]["EVENT"], "${{ github.event_name }}");
    let script = check["run"].as_str().unwrap();
    let requirement = script
        .find("if [ \"$EVENT\" = pull_request ]; then require changelog-docs; fi")
        .unwrap();
    assert!(requirement < script.find("[ -n \"$DUPLICATE\" ]").unwrap());
    assert!(script.contains("[ -n \"$DUPLICATE\" ]; then exit \"$status\""));
}

/// A metadata edit must never start an Actions run that lacks the required check.
#[test]
fn pull_request_body_and_title_edits_do_not_start_the_required_workflow() {
    let wf = workflow();
    let types = wf["on"]["pull_request"]["types"]
        .as_array()
        .expect("explicit pull_request event types");
    assert!(!types.iter().any(|action| action == "edited"));
    assert_eq!(types, &["opened", "synchronize", "reopened", "labeled"]);
    assert_eq!(wf["jobs"]["ci-gate"]["if"], "${{ always() }}");
}

/// A plan over the program limit leaves `affected` unset: the archive, its three shards, the doc tests,
/// the Windows core job and the worker jobs then run, and the serial step does not.
#[cfg(unix)]
#[test]
fn a_wide_affected_plan_runs_the_archive_the_shards_the_doc_tests_and_the_worker_jobs() {
    use super::shared_helper::condition::holds;
    use std::collections::BTreeMap;
    let wf = workflow();
    let jobs = jobs(&wf);
    let values: BTreeMap<String, String> = [
        ("rust", "true"),
        ("rust-worker", "true"),
        ("windows-required", "true"),
        ("rust-packages", ""),
        ("affected", ""),
    ]
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .into();
    for id in [
        "rust",
        "rust-cross",
        "rust-test",
        "rust-windows-core",
        "rust-worker",
        "rust-worker-guard",
    ] {
        let job_if = jobs[id]["if"].as_str().unwrap();
        assert!(holds(job_if, &values), "{id}: {job_if}");
        for step in steps(&jobs[id]) {
            let Some(step_if) = step["if"].as_str() else {
                continue;
            };
            // Partition 1 is the one that runs every step of the worker jobs.
            let step_if = step_if.replace("matrix.partition == 1", "1");
            let step_if = step_if.as_str();
            // The Python install is the one step that `affected` only adds to: a full
            // run (empty rust-packages) needs it too.
            if step["name"].as_str()
                == Some("Install pinned Python dependencies for Rust integration tests")
            {
                assert!(holds(step_if, &values), "{id}: {step_if}");
            } else if step_if.contains("affected == 'true'") {
                assert!(!holds(step_if, &values), "{id}: {step_if}");
            } else if step_if.contains("affected != 'true'") {
                assert!(holds(step_if, &values), "{id}: {step_if}");
            }
        }
    }
    let archive = step_named(&jobs["rust"], "Affected Rust tests").unwrap();
    assert!(!holds(archive["if"].as_str().unwrap(), &values));
    let matrix = jobs["rust-worker"]["strategy"]["matrix"]["partition"]
        .as_str()
        .unwrap();
    assert!(matrix.contains("&& '[1]' || '[1,2]'"), "{matrix}");
}
