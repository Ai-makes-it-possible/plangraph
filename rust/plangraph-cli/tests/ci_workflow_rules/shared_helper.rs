//! The Python shards wait for the job that builds their shared helper, and ci-gate judges what they did.
use super::{jobs, json, step_named, workflow, Command, Value};

/// Whether a job condition made of `&&` terms holds for a run in progress with these values.
fn holds(condition: &str, values: &[(&str, &str)]) -> bool {
    let inner = condition
        .strip_prefix("${{ ")
        .and_then(|text| text.strip_suffix(" }}"))
        .unwrap_or_else(|| panic!("no expression: {condition}"));
    // Without a status function GitHub adds success(), and a skipped need then skips the job.
    let mut terms = inner.split(" && ");
    assert_eq!(terms.next(), Some("!cancelled()"), "{condition}");
    let equal = |term: &str| {
        let (name, wanted) = term.split_once(" == ").unwrap_or_else(|| panic!("{term}"));
        let value = values.iter().find(|(key, _)| *key == name);
        value.unwrap_or_else(|| panic!("no value: {name}")).1 == wanted.trim_matches('\'')
    };
    terms.all(|term| {
        let group = term
            .strip_prefix('(')
            .and_then(|text| text.strip_suffix(')'));
        group.unwrap_or(term).split(" || ").any(equal)
    })
}

const RESULTS: [&str; 4] = ["success", "skipped", "failure", "cancelled"];

#[test]
fn python_shards_wait_for_the_helper_and_run_when_it_is_skipped() {
    let workflow = workflow();
    let jobs = &workflow["jobs"];
    assert_eq!(jobs["helper"]["needs"], "select");
    for (job, needs, waits_for_fixtures) in [
        ("pytest", json!(["select", "helper"]), false),
        (
            "pytest-postgres",
            json!(["select", "postgres-fixtures", "helper"]),
            true,
        ),
    ] {
        assert_eq!(jobs[job]["needs"], needs);
        let condition = jobs[job]["if"].as_str().unwrap();
        let output = format!("needs.select.outputs.{job}");
        let check = |select: &str, selected: &str, helper: &str, fixtures: &str| {
            let wanted = select == "success"
                && selected == "true"
                && matches!(helper, "success" | "skipped")
                && (fixtures == "success" || !waits_for_fixtures);
            let runs = holds(
                condition,
                &[
                    ("needs.select.result", select),
                    (&output, selected),
                    ("needs.helper.result", helper),
                    ("needs.postgres-fixtures.result", fixtures),
                ],
            );
            assert_eq!(
                runs, wanted,
                "{job}: select {select}, selected {selected:?}, helper {helper}, fixtures {fixtures}"
            );
        };
        for select in RESULTS {
            for selected in ["true", "false", ""] {
                for helper in RESULTS {
                    for fixtures in RESULTS {
                        check(select, selected, helper, fixtures);
                    }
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
        "tree-guard-mode": "required",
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
}
