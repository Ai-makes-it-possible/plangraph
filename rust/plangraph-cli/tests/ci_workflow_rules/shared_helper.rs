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
        // Without a status function GitHub adds success(), and a skipped helper then skips the job.
        assert!(condition.starts_with("${{ !cancelled() && "), "{condition}");
        // `holds` reads an output nobody supplies as empty, so the table below covers this one only.
        let outputs = condition.split("needs.select.outputs.").skip(1);
        let outputs = outputs.map(|rest| rest.split(' ').next().unwrap());
        assert_eq!(outputs.collect::<Vec<_>>(), [job], "{condition}");
        let check = |select: &str, selected: &str, helper: &str, fixtures: &str| {
            let wanted = select == "success"
                && selected == "true"
                && matches!(helper, "success" | "skipped")
                && (fixtures == "success" || !waits_for_fixtures);
            let values = [
                ("select.result", select),
                (job, selected),
                ("helper.result", helper),
                ("postgres-fixtures.result", fixtures),
            ];
            // GitHub gives a job the results of its own needs only.
            let given = values
                .into_iter()
                .filter(|(name, _)| waits_for_fixtures || !name.starts_with("postgres-fixtures"));
            let given = given.map(|(name, value)| (name.to_owned(), value.to_owned()));
            let runs = holds(condition, &given.collect());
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
}

/// A push to main saves a target directory that holds its own build only. One built on an older cache keeps
/// both sets of artifacts, grows with each changed lock file and fills the runner's disk.
#[test]
fn a_saved_build_cache_starts_from_no_older_one() {
    let workflow = workflow();
    let action = super::load(".github/actions/fleet-helper/action.yml");
    let helper = action["runs"]["steps"].as_array().unwrap();
    let restore = helper.iter().find(|step| step["id"] == "restore").unwrap();
    let keys = restore["with"]["restore-keys"].as_str().unwrap();
    assert!(
        keys.starts_with("${{ inputs.saves-cache != 'true' && format('")
            && keys.ends_with(") || '' }}"),
        "{keys}"
    );
    let mut saving = Vec::new();
    for (id, job) in jobs(&workflow) {
        let steps = super::steps(job);
        let save = steps
            .iter()
            .find(|step| step["uses"] == "./.github/actions/cache-save");
        let Some(save) = save else { continue };
        let saves = save["if"].as_str().unwrap();
        for step in &steps {
            if step["uses"] == "./.github/actions/fleet-helper" {
                assert!(saves.contains("matrix.shard == 0 && github.event_name == 'push'"));
                let told = &step["with"]["saves-cache"];
                assert_eq!(
                    told, "${{ matrix.shard == 0 && github.event_name == 'push' }}",
                    "{id}"
                );
                saving.push(id.as_str());
            } else if step["uses"] == "actions/cache/restore@v4"
                && step["with"]["path"].as_str().unwrap().contains("rust/")
            {
                // Only the partition that saves goes without an older cache.
                let own = if saves.contains("matrix.partition == 1") {
                    "${{ (matrix.partition != 1 || github.event_name != 'push') && format('"
                } else {
                    "${{ github.event_name != 'push' && format('"
                };
                let older = step["with"]["restore-keys"].as_str().unwrap();
                assert!(
                    older.starts_with(own) && older.ends_with(") || '' }}"),
                    "{id}: {older}"
                );
                saving.push(id.as_str());
            }
        }
    }
    for id in [
        "pytest",
        "pytest-postgres",
        "rust",
        "rust-lint",
        "rust-cross",
        "rust-worker",
    ] {
        assert!(saving.contains(&id), "{id} saves no build cache");
    }
}

/// The largest cache keeps dependencies only, and nothing runs after the step that removes the rest.
#[test]
fn the_test_cache_is_saved_without_the_workspace_crates() {
    let workflow = workflow();
    let steps = super::steps(&workflow["jobs"]["rust"]);
    let save = steps.last().unwrap();
    assert_eq!(save["uses"], "./.github/actions/cache-save");
    assert_eq!(
        save["with"]["clean-workspace"],
        "${{ github.workspace }}/rust/Cargo.toml"
    );
    let action = super::load(".github/actions/cache-save/action.yml");
    let steps = super::steps(&action["runs"]);
    let clean = steps
        .iter()
        .position(|step| step["name"] == "Keep only the dependencies")
        .unwrap();
    assert_eq!(steps[clean]["if"], "inputs.clean-workspace != ''");
    assert_eq!(
        steps[clean]["run"],
        "cargo clean --workspace --manifest-path \"$MANIFEST\""
    );
    assert_eq!(steps[clean + 1]["uses"], "actions/cache/save@v4");
}
