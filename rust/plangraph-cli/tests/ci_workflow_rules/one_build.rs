//! One build of the head per artifact, checked by job output before use; small checks in one job.
use super::expressions::step_runs;
use super::gate_outcomes::{gate, green_needs};
use super::{jobs, load, needs, step_named, steps, workflow, Command, Value};
use serde_json::json;
use std::path::Path;

/// Run one workflow step script and report success, standard output and standard error.
pub(super) fn bash(script: &str, dir: &Path, envs: &[(&str, &str)]) -> (bool, String, String) {
    let out = Command::new("bash")
        .args(["-c", script])
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .envs(envs.iter().copied())
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The text a step runs, whether it is a shell step or a bounded step.
pub(super) fn script(step: &Value) -> &str {
    step["run"]
        .as_str()
        .or_else(|| step["with"]["command"].as_str())
        .unwrap_or("")
}

#[test]
fn the_small_checks_are_one_job_with_one_checkout_that_ci_gate_needs() {
    let wf = workflow();
    let jobs = jobs(&wf);
    for gone in ["scrub", "file-size", "changelog-docs", "rust-lint"] {
        assert!(!jobs.contains_key(gone), "{gone} is a job again");
    }
    assert!(needs(&wf, "ci-gate").iter().any(|id| id == "new-code-lang"));
    assert_eq!(jobs["new-code-lang"]["name"], "New code is Rust");
    let checkouts = steps(&jobs["new-code-lang"])
        .into_iter()
        .filter(|step| step["uses"] == "actions/checkout@v4")
        .count();
    assert_eq!(checkouts, 1);
}

/// Every check step with its exact condition: none waits for the success of an earlier step.
#[test]
fn every_small_check_runs_after_an_earlier_one_failed() {
    let wf = workflow();
    let unique = "!cancelled() && needs.select.outputs.duplicate == ''";
    let hosted =
        "!cancelled() && needs.select.outputs.rust == 'true' && env.CI_SELF_HOSTED_RUN != '1'";
    let pool = "!cancelled() && env.CI_SELF_HOSTED_RUN == '1'";
    let expected = [
        ("new-code-lang", "scrub", unique.to_owned()),
        ("new-code-lang", "file-size", unique.to_owned()),
        ("new-code-lang", "new-code", unique.to_owned()),
        ("new-code-lang", "trailers", format!("{unique} && (github.event_name == 'pull_request' || github.event_name == 'push')")),
        ("new-code-lang", "migration", format!("{unique} && github.event_name == 'pull_request' && needs.select.outputs.full == 'true'")),
        ("new-code-lang", "spec-links", "!cancelled() && (github.event_name == 'pull_request' || github.event_name == 'merge_group') && needs.select.outputs.base != ''".to_owned()),
        ("new-code-lang", "changelog", "!cancelled()".to_owned()),
        ("new-code-lang", "rust-cache", hosted.to_owned()),
        ("new-code-lang", "fmt", hosted.to_owned()),
        ("new-code-lang", "clippy", hosted.to_owned()),
        ("rust-cross", "fmt", pool.to_owned()),
        ("rust-cross", "clippy", pool.to_owned()),
    ];
    for (job, id, condition) in &expected {
        let step = steps(&wf["jobs"][job])
            .into_iter()
            .find(|step| step["id"] == *id)
            .unwrap_or_else(|| panic!("{job}: {id}"));
        assert_eq!(step["if"], format!("${{{{ {condition} }}}}"), "{job}: {id}");
        assert!(step["continue-on-error"].is_null(), "{step}");
    }
    let listed = expected
        .iter()
        .filter(|row| row.0 == "new-code-lang")
        .count();
    let found = steps(&wf["jobs"]["new-code-lang"])
        .iter()
        .filter(|step| step["id"].is_string())
        .count();
    assert_eq!(found, listed, "a check step without a pinned condition");
}

#[test]
fn ci_gate_reads_each_check_from_the_outcome_of_its_own_step() {
    let wf = workflow();
    for job in ["new-code-lang", "rust-cross"] {
        for (name, value) in wf["jobs"][job]["outputs"].as_object().unwrap() {
            assert_eq!(value, &format!("${{{{ steps.{name}.outcome }}}}"), "{job}");
            assert!(steps(&wf["jobs"][job])
                .iter()
                .any(|step| step["id"] == **name));
        }
    }
    let gate = steps(&wf["jobs"]["ci-gate"]);
    let used: Vec<String> = gate
        .iter()
        .filter_map(|step| step["env"].as_object())
        .flat_map(|env| env.values())
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    for job in ["new-code-lang", "rust-cross"] {
        assert!(
            !used
                .iter()
                .any(|value| value.contains(&format!("needs.{job}.result"))),
            "ci-gate reads the whole result of {job}"
        );
    }
    let mut outputs: Vec<&String> = wf["jobs"]["new-code-lang"]["outputs"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    outputs.sort();
    let step = step_named(&wf["jobs"]["ci-gate"], "Gate").unwrap();
    for (variable, name) in [("FMT", "fmt"), ("CLIPPY", "clippy")] {
        for job in ["new-code-lang", "rust-cross"] {
            let binding = step["env"][variable].as_str().unwrap();
            assert!(
                binding.contains(&format!("needs.{job}.outputs.{name} ")),
                "{variable}"
            );
        }
    }
    for name in outputs {
        let reference = format!("needs.new-code-lang.outputs.{name} }}}}");
        assert!(
            used.iter().any(|value| value.contains(&reference)),
            "ci-gate never reads {name}"
        );
    }
}

#[test]
fn a_failed_small_check_is_reported_under_its_old_name_and_fails_the_job() {
    let wf = workflow();
    let job = &wf["jobs"]["new-code-lang"];
    let report = step_named(job, "Report each check by name").unwrap();
    assert_eq!(report["if"], "${{ !cancelled() }}");
    assert_eq!(steps(job).last().unwrap(), &report);
    let env = report["env"].as_object().unwrap();
    for step in steps(job).iter().filter_map(|step| step["id"].as_str()) {
        let outcome = format!("steps.{step}.outcome");
        assert!(
            step == "rust-cache" || env.values().any(|v| v.as_str().unwrap().contains(&outcome)),
            "{step} is not reported"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let summary = dir.path().join("summary");
    for (variable, name) in [
        ("SCRUB", "Public scrub: no private names or secrets"),
        ("FILE_SIZE", "File size limit (400 lines)"),
        ("NEW_CODE", "New code is Rust"),
        ("CHANGELOG", "Changelog fragment and docs"),
        ("LINT", "Rust lint: fmt and clippy"),
    ] {
        std::fs::write(&summary, "").unwrap();
        let mut envs = vec![
            ("GITHUB_STEP_SUMMARY", summary.to_str().unwrap()),
            ("SCRUB", "success"),
            ("FILE_SIZE", "success"),
            ("NEW_CODE", "success skipped skipped"),
            ("CHANGELOG", "skipped success"),
            ("LINT", "skipped skipped"),
        ];
        let (green, log, _) = bash(script(report), dir.path(), &envs);
        assert!(green, "{log}");
        assert!(log.contains("Rust lint: fmt and clippy: skipped"), "{log}");
        envs.push((variable, "failure success"));
        let (green, log, _) = bash(script(report), dir.path(), &envs);
        assert!(!green, "{variable}");
        assert!(log.contains(&format!("::error::{name} failed")), "{log}");
        assert!(std::fs::read_to_string(&summary)
            .unwrap()
            .contains(&format!("{name}: failure")));
    }
}

/// The composite is the only door to the shared helper, and every user of it states the digest.
#[test]
fn every_consumer_checks_its_artifact_against_the_job_output() {
    let wf = workflow();
    let mut users = vec![];
    let full = "${{ needs.select.outputs.full == 'true' }}";
    for (id, job) in jobs(&wf) {
        for step in steps(job) {
            if step["uses"] == "./.github/actions/fleet-helper" {
                users.push(id.as_str());
                if id != "readme-clean" {
                    assert_eq!(step["with"]["shared"], full, "{id}");
                }
                assert_eq!(
                    step["with"]["sha256"], "${{ needs.helper.outputs.sha256 }}",
                    "{id}"
                );
                assert!(needs(&wf, id).iter().any(|need| need == "helper"), "{id}");
            }
        }
    }
    users.sort_unstable();
    assert_eq!(users, ["pytest", "pytest-postgres", "readme-clean"]);
    assert_eq!(
        wf["jobs"]["helper"]["outputs"]["sha256"],
        "${{ steps.sum.outputs.sha256 }}"
    );
}

/// An archive is downloaded, checked against the job output and only then used.
#[test]
fn every_archive_is_checked_against_the_job_output_before_its_first_use() {
    let wf = workflow();
    for (job, name, output, archive) in [
        (
            "pytest-postgres",
            "Verify the PostgreSQL fixtures",
            "needs.postgres-fixtures.outputs.sha256",
            "postgres-fixtures.tar.zst",
        ),
        (
            "rust-test",
            "Verify the Rust test archive",
            "needs.rust.outputs.rust-tests-sha256",
            "rust-tests.tar.zst",
        ),
    ] {
        let list = steps(&wf["jobs"][job]);
        let verify = list.iter().position(|step| step["name"] == name).unwrap();
        assert_eq!(
            list[verify]["env"]["SHA256"],
            format!("${{{{ {output} }}}}")
        );
        assert!(list[verify]["continue-on-error"].is_null());
        let first_use = list
            .iter()
            .position(|step| step["name"] != name && script(step).contains(archive))
            .unwrap();
        assert!(verify < first_use, "{job}: used before it is checked");
        let producer = output.split('.').nth(1).unwrap();
        assert!(needs(&wf, job).iter().any(|id| id == producer), "{job}");
        for shard in 0..4 {
            let lookup = |key: &str| match key {
                "matrix.shard" => json!(shard),
                "success()" | "always()" => json!(true),
                "cancelled()" | "failure()" => json!(false),
                _ => Value::Null,
            };
            let runs = |step: &&Value| step_runs(step["if"].as_str(), &lookup);
            let reads = |step: &&Value| step["name"] != name && script(step).contains(archive);
            if list.iter().filter(|step| reads(step)).any(runs) {
                assert!(
                    runs(&list[verify]),
                    "{job}: shard {shard} reads an unchecked archive"
                );
            }
        }
    }
}

#[test]
fn a_missing_or_changed_artifact_fails_the_test_job() {
    let wf = workflow();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("postgres-fixtures.tar.zst"), "fixtures").unwrap();
    std::fs::write(dir.path().join("rust-tests.tar.zst"), "tests").unwrap();
    let here = dir.path().to_str().unwrap();
    for (job, name, archive) in [
        (
            "pytest-postgres",
            "Verify the PostgreSQL fixtures",
            "postgres-fixtures.tar.zst",
        ),
        (
            "rust-test",
            "Verify the Rust test archive",
            "rust-tests.tar.zst",
        ),
    ] {
        let good = bash(
            &format!("sha256sum {archive} | cut -d' ' -f1"),
            dir.path(),
            &[],
        )
        .1;
        let step = step_named(&wf["jobs"][job], name).unwrap();
        let run = |sha256: &str, temp: &str| {
            let envs = [
                ("SHA256", sha256),
                ("RUNNER_TEMP", temp),
                ("RUST_SHARD_DIR", temp),
            ];
            bash(script(step), dir.path(), &envs).0
        };
        assert!(run(good.trim(), here), "{job}");
        assert!(!run(&"0".repeat(64), here), "{job}: changed");
        assert!(!run("", here), "{job}: no output");
        assert!(!run(good.trim(), "/nonexistent"), "{job}: no archive");
    }
}

/// A run that shares the helper has no build of its own to fall back on.
#[test]
fn a_local_build_never_stands_in_for_the_helper_of_the_run() {
    let action = load(".github/actions/fleet-helper/action.yml");
    let mut builds = 0;
    for step in steps(&action["runs"]) {
        if script(step).contains("cargo build") || step["uses"] == "actions/cache/restore@v4" {
            builds += 1;
            assert_eq!(step["if"], "inputs.shared != 'true'", "{step}");
        }
    }
    assert_eq!(builds, 2);
}

#[test]
fn python_shards_compile_no_part_of_the_head_beside_the_helper() {
    let wf = workflow();
    for step in steps(&wf["jobs"]["pytest"]) {
        assert!(!script(step).contains("cargo build"), "{step}");
    }
    let readme = &wf["jobs"]["readme-clean"];
    let fleet = steps(readme)
        .into_iter()
        .find(|step| step["uses"] == "./.github/actions/fleet-helper")
        .unwrap();
    assert_eq!(
        fleet["with"]["shared"],
        "${{ needs.helper.result != 'skipped' }}"
    );
}

/// A job that failed before its first check step has no outcome to show for any of them.
#[test]
fn a_failed_small_job_fails_every_check_name_of_the_base_gate() {
    let mut needs = green_needs();
    let lint = json!({"fmt": "success", "clippy": "success"});
    needs["new-code-lang"] = json!({"result": "failure", "outputs": lint});
    let (passed, log) = gate(&needs);
    assert!(!passed, "{log}");
    for refusal in [
        "scrub: skipped",
        "file-size: skipped",
        "new-code-lang: skipped",
        "changelog-docs: skipped",
    ] {
        assert!(log.contains(refusal), "{refusal}: {log}");
    }
}

#[test]
fn ci_gate_runs_no_program_built_from_the_head() {
    let wf = workflow();
    for step in steps(&wf["jobs"]["ci-gate"]) {
        let uses = step["uses"].as_str().unwrap_or("");
        assert!(
            !uses.starts_with("./") || uses == "./.github/actions/setup-rust",
            "{step}"
        );
        assert!(!uses.contains("artifact"), "{step}");
        let builds: Vec<_> = script(step)
            .lines()
            .filter(|line| line.contains("cargo run") || line.contains("cargo build"))
            .collect();
        match step["name"].as_str().unwrap_or("") {
            "Build the base CI policy" | "Gate" => {}
            "Verify computed GO" => assert!(
                builds.len() == 1
                    && builds[0]
                        .trim()
                        .starts_with("(cd \"$source\" && cargo run "),
                "{builds:?}"
            ),
            _ => assert!(builds.is_empty(), "{step}"),
        }
    }
    for (name, command) in [
        (
            "Require MIGRATION on a keeper schema rise",
            "land-train require-migration",
        ),
        ("Post ci-full evidence", "ci ci-full"),
    ] {
        let text = script(step_named(&wf["jobs"]["ci-gate"], name).unwrap());
        assert!(
            text.lines()
                .any(|line| line.contains(command) && line.contains("CI_BASE_POLICY")),
            "{name}: {text}"
        );
    }
}
