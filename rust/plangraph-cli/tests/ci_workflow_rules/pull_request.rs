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
    assert_eq!(
        wf["jobs"]["ci-gate"]["if"],
        "${{ always() && needs.select.outputs.schedule-idle != 'true' }}"
    );
}
