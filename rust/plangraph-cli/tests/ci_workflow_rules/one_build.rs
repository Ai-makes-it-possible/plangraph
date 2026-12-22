//! One build of the head per artifact, checked by job output; small checks in one job; no head build in ci-gate.
use super::{jobs, needs, step_named, steps, workflow, Command, Value};
use std::path::Path;

/// Run one workflow step script and report whether it succeeded, with its standard error.
fn bash(script: &str, dir: &Path, envs: &[(&str, &str)]) -> (bool, String, String) {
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
fn script(step: &Value) -> &str {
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
    let checkouts = steps(&jobs["new-code-lang"])
        .into_iter()
        .filter(|step| step["uses"] == "actions/checkout@v4")
        .count();
    assert_eq!(checkouts, 1);
}

#[test]
fn every_small_check_runs_after_an_earlier_one_failed() {
    let wf = workflow();
    let list = steps(&wf["jobs"]["new-code-lang"]);
    let checks: Vec<_> = list.iter().filter(|step| step["id"].is_string()).collect();
    assert!(checks.len() >= 10, "{checks:?}");
    for step in checks {
        let condition = step["if"].as_str().unwrap_or("");
        assert!(condition.starts_with("${{ !cancelled()"), "{step}");
        assert!(step["continue-on-error"].is_null(), "{step}");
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
        envs.push((variable, "success failure"));
        let (green, log, _) = bash(script(report), dir.path(), &envs);
        assert!(!green, "{variable}");
        assert!(log.contains(&format!("::error::{name} failed")), "{log}");
        assert!(std::fs::read_to_string(&summary)
            .unwrap()
            .contains(&format!("{name}: failure")));
    }
}

#[test]
fn a_failed_small_job_fails_every_check_name_of_the_base_gate() {
    let wf = workflow();
    let gate = step_named(&wf["jobs"]["ci-gate"], "Gate").unwrap();
    assert_eq!(
        gate["env"]["CHECKS_RESULT"],
        "${{ needs.new-code-lang.result }}"
    );
    let dir = tempfile::tempdir().unwrap();
    let needs =
        r#"{"select":{"result":"success","outputs":{}},"new-code-lang":{"result":"success"}}"#;
    for (result, passes) in [("success", true), ("failure", false), ("", false)] {
        let (green, _, stderr) = bash(
            gate["run"].as_str().unwrap(),
            dir.path(),
            &[
                ("CI_BASE_POLICY", "fixture_policy"),
                ("BASH_FUNC_fixture_policy%%", POLICY),
                ("EVENT", "push"),
                ("BASE_SHA", "base"),
                ("HEAD_SHA", "head"),
                ("PR_BASE_REF", ""),
                ("PR_HEAD_REF", "main"),
                ("PR_LABELS", "[]"),
                ("SELECT_FULL", "false"),
                ("SELECT_AFFECTED", ""),
                ("SELECT_TESTED", ""),
                ("SELECT_DUPLICATE", ""),
                ("SELECT_RUST_PACKAGES", ""),
                ("CHECKS_RESULT", result),
                ("NEEDS_JSON", needs),
            ],
        );
        assert_eq!(green, passes, "{result}: {stderr}");
    }
}

/// A base policy that passes only when the three former job names carry a success.
const POLICY: &str = r#"() { for name in scrub file-size changelog-docs; do
  [[ "$4" == *"\"$name\":{\"result\":\"success\"}"* ]] || return 1; done; }"#;

#[test]
fn ci_gate_runs_no_program_built_from_the_head() {
    let wf = workflow();
    let gate = &wf["jobs"]["ci-gate"];
    for step in steps(gate) {
        let text = script(step);
        if step["name"] == "Build the base CI policy" {
            continue;
        }
        for line in text.lines().filter(|line| {
            let line = line.trim_start();
            line.starts_with("cargo run") || line.starts_with("cargo build")
        }) {
            // The dispatch and new-ref fallback has no base commit to build a program from.
            assert!(
                step["name"] == "Gate"
                    || line.contains("--manifest-path \"$source/rust/Cargo.toml\"")
                        && text.contains("git archive HEAD^1"),
                "{step}"
            );
        }
        assert!(
            !text.contains("$(cargo") && !text.contains("GH_TOKEN cargo"),
            "{step}"
        );
        assert!(
            !step["uses"].as_str().unwrap_or("").contains("artifact"),
            "{step}"
        );
    }
    for (name, command) in [
        ("Verify computed GO", "land-train go-verify"),
        (
            "Require MIGRATION on a keeper schema rise",
            "land-train require-migration",
        ),
        ("Post ci-full evidence", "ci ci-full"),
    ] {
        let text = script(step_named(gate, name).unwrap());
        assert!(
            text.lines()
                .any(|line| line.contains("$CI_BASE_POLICY") || line.contains("${CI_BASE_POLICY:?"))
                && text.contains(command),
            "{name}: {text}"
        );
    }
}

/// Every consumer of a head artifact, with the job output that carries its SHA-256.
const CONSUMERS: [(&str, &str, &str); 5] = [
    (
        "readme-clean",
        "Verify the shared helper",
        "needs.helper.outputs.sha256",
    ),
    (
        "pytest",
        "Verify the shared helper",
        "needs.helper.outputs.sha256",
    ),
    (
        "pytest-postgres",
        "Verify the shared helper",
        "needs.helper.outputs.sha256",
    ),
    (
        "pytest-postgres",
        "Verify the PostgreSQL fixtures",
        "needs.postgres-fixtures.outputs.sha256",
    ),
    (
        "rust-test",
        "Verify the Rust test archive",
        "needs.rust.outputs.rust-tests-sha256",
    ),
];

#[test]
fn every_consumer_checks_its_artifact_against_the_job_output() {
    let wf = workflow();
    for (job, name, output) in CONSUMERS {
        let step = step_named(&wf["jobs"][job], name).unwrap_or_else(|| panic!("{job}: {name}"));
        assert_eq!(
            step["env"]["SHA256"],
            format!("${{{{ {output} }}}}"),
            "{job}"
        );
        assert!(step["continue-on-error"].is_null());
        let producer = output.split('.').nth(1).unwrap();
        assert!(needs(&wf, job).iter().any(|id| id == producer), "{job}");
        assert!(wf["jobs"][producer]["outputs"]
            .as_object()
            .unwrap()
            .contains_key(output.rsplit('.').next().unwrap()));
    }
}

#[test]
fn a_missing_or_changed_artifact_fails_the_test_job() {
    let wf = workflow();
    let dir = tempfile::tempdir().unwrap();
    let helper = dir.path().join("fleet-helper");
    std::fs::create_dir(&helper).unwrap();
    for name in [
        "pg-spawnd",
        "plangraph",
        "pg-policy",
        "libpg_spawnd.so",
        "tree",
    ] {
        std::fs::write(helper.join(name), name).unwrap();
    }
    std::fs::write(dir.path().join("postgres-fixtures.tar.zst"), "fixtures").unwrap();
    std::fs::write(dir.path().join("rust-tests.tar.zst"), "tests").unwrap();
    let root = dir.path().to_str().unwrap();
    let sum = |text: &str| bash(text, dir.path(), &[]).1.trim().to_owned();
    let helper_sum = sum("cd fleet-helper && sha256sum pg-spawnd plangraph pg-policy libpg_spawnd.so tree | sha256sum | cut -d' ' -f1");
    let fixtures_sum = sum("sha256sum postgres-fixtures.tar.zst | cut -d' ' -f1");
    let tests_sum = sum("sha256sum rust-tests.tar.zst | cut -d' ' -f1");
    let shared = helper.join("plangraph");
    for (job, name, good) in [
        ("pytest", "Verify the shared helper", &helper_sum),
        (
            "pytest-postgres",
            "Verify the PostgreSQL fixtures",
            &fixtures_sum,
        ),
        ("rust-test", "Verify the Rust test archive", &tests_sum),
    ] {
        let step = step_named(&wf["jobs"][job], name).unwrap();
        let run = |sha256: &str, temp: &str| {
            bash(
                script(step),
                dir.path(),
                &[
                    ("SHA256", sha256),
                    ("RUNNER_TEMP", temp),
                    ("RUST_SHARD_DIR", temp),
                    ("PLANGRAPH_BIN", shared.to_str().unwrap()),
                ],
            )
            .0
        };
        assert!(run(good, root), "{job}: {name}");
        assert!(!run(&"0".repeat(64), root), "{job}: changed");
        assert!(!run("", root), "{job}: no output");
        assert!(!run(good, "/nonexistent"), "{job}: no artifact");
    }
}

#[test]
fn a_local_build_never_stands_in_for_the_helper_of_the_run() {
    let wf = workflow();
    let step = step_named(&wf["jobs"]["pytest"], "Verify the shared helper").unwrap();
    assert_eq!(step["if"], "needs.helper.result != 'skipped'");
    let dir = tempfile::tempdir().unwrap();
    let (green, _, stderr) = bash(
        script(step),
        dir.path(),
        &[
            ("SHA256", "any"),
            ("RUNNER_TEMP", dir.path().to_str().unwrap()),
            ("PLANGRAPH_BIN", "/elsewhere/target/release/plangraph"),
        ],
    );
    assert!(!green && stderr.contains("is missing"), "{stderr}");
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
