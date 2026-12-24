//! The Python shards wait for the job that builds their shared helper, and ci-gate judges what they did.
use super::{jobs, json, step_named, workflow, Command, Value};
use condition::holds;

#[path = "condition.rs"]
pub(super) mod condition;

const RESULTS: [&str; 4] = ["success", "skipped", "failure", "cancelled"];

#[test]
fn python_shards_wait_for_the_helper_and_run_when_it_is_skipped() {
    let workflow = workflow();
    let jobs = &workflow["jobs"];
    assert_eq!(jobs["helper"]["needs"], "select");
    for job in ["pytest", "pytest-postgres"] {
        // The PostgreSQL shards wait for no Rust build either: ci-gate reads the fixture job itself.
        assert_eq!(jobs[job]["needs"], json!(["select", "helper"]));
        let condition = jobs[job]["if"].as_str().unwrap();
        // Without a status function GitHub adds success(), and a skipped helper then skips the job.
        assert!(condition.starts_with("${{ !cancelled() && "), "{condition}");
        // `holds` reads an output nobody supplies as empty, so the table below covers this one only.
        let outputs = condition.split("needs.select.outputs.").skip(1);
        let outputs = outputs.map(|rest| rest.split(' ').next().unwrap());
        assert_eq!(outputs.collect::<Vec<_>>(), [job], "{condition}");
        for select in RESULTS {
            for selected in ["true", "false", ""] {
                for helper in RESULTS {
                    let wanted = select == "success"
                        && selected == "true"
                        && matches!(helper, "success" | "skipped");
                    let given = [
                        ("select.result", select),
                        (job, selected),
                        ("helper.result", helper),
                    ];
                    let given = given.map(|(name, value)| (name.to_owned(), value.to_owned()));
                    assert_eq!(
                        holds(condition, &given.into_iter().collect()),
                        wanted,
                        "{job}: select {select}, selected {selected:?}, helper {helper}"
                    );
                }
            }
        }
    }
}

/// The needs of ci-gate in a full run where every job succeeded, except the ones given here.
fn full_run(workflow: &Value, results: &[(&str, &str)]) -> Value {
    let mut needs = Value::Object(
        jobs(workflow)
            .keys()
            .filter(|id| *id != "ci-gate")
            .map(|id| (id.clone(), json!({"result": "success", "outputs": {}})))
            .collect(),
    );
    needs["select"]["outputs"] = json!({
        "full": "true", "pytest": "true", "pytest-postgres": "true", "rust": "true",
        "rust-worker": "true", "rust-spike": "true", "browser": "true",
        "ui": "true", "tree-guard-mode": "required",
    });
    for (job, result) in results {
        needs[*job]["result"] = json!(result);
    }
    needs
}

/// The verdicts of the two gate steps: the program's, and the script's over the jobs beside the suites.
fn verdicts(workflow: &Value, needs: &Value) -> (bool, bool) {
    let program = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(super::root())
        .args(["ci", "gate", "--event", "merge_group", "--base-ref", ""])
        .args(["--head-ref", "gh-readonly-queue/main/pr-1", "--labels"])
        .args(["[]", "--needs", &needs.to_string()])
        .env_remove("GITHUB_ENV")
        .output()
        .unwrap();
    let step = step_named(
        &workflow["jobs"]["ci-gate"],
        "Gate (jobs added beside the suites)",
    );
    let script = Command::new("bash")
        .args(["-c", step.unwrap()["run"].as_str().unwrap()])
        .env("NEEDS_JSON", needs.to_string())
        .envs([
            ("EVENT", "merge_group"),
            ("SELECT_RESULT", "success"),
            ("DUPLICATE", ""),
            ("FULL", "true"),
            ("AFFECTED", ""),
            ("RUST", "true"),
            ("RUST_WORKER", "true"),
            ("PYTEST", "true"),
            ("PYTEST_PG", "true"),
            ("UI", "true"),
            ("WINDOWS_REQUIRED", "false"),
        ])
        .output()
        .unwrap();
    (program.status.success(), script.status.success())
}

#[test]
fn a_failed_helper_or_a_skipped_selected_shard_keeps_the_gate_red() {
    let workflow = workflow();
    let judge = |results: &[(&str, &str)]| verdicts(&workflow, &full_run(&workflow, results));
    assert_eq!(judge(&[]), (true, true));
    for helper in ["failure", "cancelled", "skipped"] {
        let results = [
            ("helper", helper),
            ("pytest", "skipped"),
            ("pytest-postgres", "skipped"),
        ];
        assert_eq!(judge(&results), (false, false), "helper {helper}");
        // The helper alone turns the gate red, whatever the shards did.
        assert_eq!(judge(&results[..1]), (true, false), "helper {helper}");
    }
    for job in ["pytest", "pytest-postgres"] {
        assert_eq!(judge(&[(job, "skipped")]), (false, true), "{job}");
    }
    // The program and the script each refuse a run whose PostgreSQL fixtures did not pass.
    for result in ["failure", "cancelled", "skipped"] {
        assert_eq!(
            judge(&[("postgres-fixtures", result)]),
            (false, false),
            "{result}"
        );
    }
}
