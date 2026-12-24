#![cfg(unix)]

use super::{json, root, steps, workflow, Command, Value};

/// The scheduled changelog job succeeds without comparing a commit to itself.
#[test]
fn scheduled_changelog_skips_the_range_check() {
    let wf = workflow();
    let job = &wf["jobs"]["changelog-docs"];
    let check = steps(job)
        .into_iter()
        .find(|step| !step["env"]["CHANGELOG_BASE"].is_null())
        .unwrap();
    assert_eq!(check["if"], "github.event_name != 'schedule'");
    assert!(!check["env"]["CHANGELOG_BASE"]
        .as_str()
        .unwrap()
        .contains("schedule"));
}

/// Run the actual workflow command with pytest replaced by an argv capture.
fn invocation(job: &Value, full: bool) -> (String, Vec<String>) {
    invocation_with_ids(job, full, "")
}

/// Capture the options from the workflow after its tree-guard node list is read.
fn invocation_with_ids(job: &Value, full: bool, ids: &str) -> (String, Vec<String>) {
    invocation_for(job, full, ids, "pull_request")
}

/// Capture the options for a particular event without executing pytest.
fn invocation_for(job: &Value, full: bool, ids: &str, event: &str) -> (String, Vec<String>) {
    let steps = steps(job);
    let checkout = steps
        .iter()
        .find(|step| step["uses"] == "actions/checkout@v4")
        .expect("checkout for the affected test range");
    assert_eq!(checkout["with"]["fetch-depth"], 0);
    let command = steps
        .iter()
        .find(|step| {
            step["name"]
                .as_str()
                .is_some_and(|s| s.starts_with("pytest ("))
        })
        .expect("pytest step")["with"]["command"]
        .as_str()
        .expect("pytest command");
    assert!(!command.contains("pull_request"));
    let command = command.replace("${{ needs.select.outputs.full }}", &full.to_string());
    let output = Command::new("bash")
        .args([
            "-ec",
            &format!("python() {{ printf '%s\\n' \"${{PYTEST_ADDOPTS-}}\" \"$@\"; }}\nguard_ids() {{ [[ \"$*\" == *--deselect-options ]] && printf '%s\\n' \"$GUARD_OPTIONS\"; }}\n{command}"),
        ])
        .current_dir(root())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("BASE_SHA", "fixture-base")
        .env("GITHUB_EVENT_NAME", event)
        .env("TREE_GUARD_MODE", if ids.is_empty() { "" } else { "required" })
        .env("GUARD_OPTIONS", ids)
        .env("PLANGRAPH_CI_BIN", "guard_ids")
        .env("CANDIDATE_SHA", "fixture-head")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let mut lines = stdout.lines();
    let options = lines.next().expect("pytest options").to_owned();
    (options, lines.map(str::to_owned).collect())
}

/// Queue selection leaves the test files unbounded and exercises the full Postgres suite when selected.
#[test]
fn merge_group_pytest_has_no_local_file_cap() {
    let wf = workflow();
    let general = &wf["jobs"]["pytest"];
    for full in [false, true] {
        let (_, args) = invocation_for(general, full, "", "merge_group");
        assert_eq!(args.iter().any(|arg| arg == "--full"), full);
        for cap in ["--local", "--files-only", "--keep-local-bound"] {
            assert!(!args.iter().any(|arg| arg == cap), "{args:?}");
        }
    }
    let (_, args) = invocation_for(&wf["jobs"]["pytest-postgres"], false, "", "merge_group");
    assert!(args.iter().any(|arg| arg == "--full"), "{args:?}");
    assert!(
        args.iter()
            .any(|arg| arg == "tests/test_host_online_install.py"),
        "{args:?}"
    );

    let check = super::step_named(general, "Check nonempty selection").unwrap();
    let command = check["with"]["command"]
        .as_str()
        .unwrap()
        .replace("${{ github.event_name }}", "merge_group")
        .replace("${{ needs.select.outputs.full }}", "false");
    let dir = tempfile::tempdir().unwrap();
    let output = Command::new("bash")
        .args(["-ec", &format!("python() {{ if [[ $1 == -c ]]; then cat \"$RUNNER_TEMP/plan.json\"; else printf '%s\\n' \"$@\"; fi; }}\n{command}")])
        .env("BASE_SHA", "fixture-base")
        .env("RUNNER_TEMP", dir.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let args = String::from_utf8(output.stdout).unwrap();
    assert!(args.contains("tools/affected_tests.py"), "{args}");
    assert!(
        !args.contains("--local") && !args.contains("--files-only"),
        "{args}"
    );
}

/// A narrowed queue run executes the general Python test files that name a changed page, nested folders
/// included. The pages and the test files that read them are copies of the real ones.
#[test]
fn a_changed_page_runs_the_python_tests_that_read_it() {
    let wf = workflow();
    let general = &wf["jobs"]["pytest"];
    let step = super::step_named(general, "Python tests that read a changed page").unwrap();
    assert_eq!(
        step["if"],
        "${{ matrix.shard == 0 && github.event_name == 'merge_group' && needs.select.outputs.full != 'true' }}"
    );
    // A shard value would drop most of the selected tests.
    assert_eq!(step["env"]["PYTEST_SHARD"], "");
    assert_eq!(
        step["env"]["TREE_GUARD_MODE"],
        "${{ needs.select.outputs.tree-guard-mode }}"
    );
    assert_eq!(step["env"]["CANDIDATE_SHA"], "${{ github.sha }}");
    let command = step["with"]["command"].as_str().unwrap();
    // The page step leaves the same files to the database shards as the step before it.
    let whole = super::step_named(general, "pytest (affected_tests.py run)").unwrap();
    let whole = whole["with"]["command"].as_str().unwrap();
    let partition = &whole[whole.find("explicit_pg=(").unwrap()..];
    let partition = &partition[..partition.find("} | sort -u)").unwrap()];
    assert!(command.contains(partition), "{partition}");

    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=ci", "-c", "user.email=ci@example.invalid"])
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    for name in ["docs", "tests/hooks", "changelog.d"] {
        std::fs::create_dir_all(dir.path().join(name)).unwrap();
    }
    let page = "docs/SPAWNER.md";
    let by_path = "tests/test_quota_pause_target.py";
    let by_parts = "tests/test_spawner_docs_contract.py";
    let other = "tests/test_turn_budget_fallback_docs.py";
    let nested = "tests/hooks/test_bash_guard_tests_rule.py";
    let globbing = "tests/test_changelog_fragments.py";
    for name in [
        page,
        by_path,
        by_parts,
        other,
        nested,
        globbing,
        "docs/turn-budget-hook.md",
        "docs/TESTING.md",
    ] {
        let text = std::fs::read_to_string(root().join(name)).unwrap();
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    // A keeper file and a browser test that name the page belong to other jobs.
    let elsewhere = ["tests/test_keeper_page.py", "tests/browser/test_page.py"];
    std::fs::create_dir_all(dir.path().join("tests/browser")).unwrap();
    for name in elsewhere {
        std::fs::write(dir.path().join(name), "PAGE = 'SPAWNER.md'\n").unwrap();
    }
    std::fs::write(dir.path().join("changelog.d/ITEM.md"), "- one\n").unwrap();
    let run = |change: &str, mode: &str, status: &str| {
        git(&["add", "."]);
        git(&["commit", "--allow-empty", "-qm", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        let file = dir.path().join(change);
        std::fs::write(&file, std::fs::read_to_string(&file).unwrap() + "\n").unwrap();
        git(&["commit", "-qam", "change"]);
        Command::new("bash")
            .args(["-euo", "pipefail", "-c"])
            .arg(format!(
                "python() {{ printf 'options %s\\n' \"${{PYTEST_ADDOPTS-}}\"; printf 'ran %s\\n' \"$@\"; return {status}; }}\nguard_ids() {{ printf '%s\\n' --deselect=guard; }}\n{command}"
            ))
            .current_dir(dir.path())
            .env("BASE_SHA", base)
            .env("CANDIDATE_SHA", "fixture-head")
            .env("PLANGRAPH_CI_BIN", "guard_ids")
            .env("TREE_GUARD_MODE", mode)
            .env_remove("PYTEST_ADDOPTS")
            .output()
            .unwrap()
    };
    let green = |change: &str| {
        let out = run(change, "", "0");
        assert!(out.status.success(), "{change}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let ran = |output: &str, file: &str| output.lines().any(|line| line == format!("ran {file}"));
    let output = green(page);
    assert!(ran(&output, by_path) && ran(&output, by_parts), "{output}");
    assert!(!ran(&output, other) && !ran(&output, globbing), "{output}");
    assert!(elsewhere.iter().all(|file| !ran(&output, file)), "{output}");
    let output = green("docs/turn-budget-hook.md");
    assert!(ran(&output, other) && !ran(&output, by_path), "{output}");
    let output = green("docs/TESTING.md");
    assert!(ran(&output, nested), "{output}");
    let output = green("changelog.d/ITEM.md");
    assert!(ran(&output, globbing), "{output}");
    // The tree guards of the step before are not run again; a file of guards alone is no failure.
    for (status, success) in [("0", true), ("5", true), ("1", false)] {
        let out = run(page, "required", status);
        assert_eq!(out.status.success(), success, "{status}: {out:?}");
        let output = String::from_utf8(out.stdout).unwrap();
        assert!(output.contains("--deselect=guard"), "{output}");
    }
    assert!(!run(page, "", "5").status.success());
    // A change without a page starts no Python.
    assert_eq!(green(by_path), "No page changed.\n");
}

/// Pytest splits PYTEST_ADDOPTS with shell quoting on both workflow routes.
#[test]
fn tree_guard_deselect_keeps_spaces_and_brackets_in_one_option() {
    let wf = workflow();
    let ids = [
        "tests/test_example.py::test_case[with spaces]",
        "tests/test_example.py::test_case[it's \"quoted\" \\ input]",
    ];
    let encoded = r#"--deselect='tests/test_example.py::test_case[with spaces]' --deselect='tests/test_example.py::test_case[it'"'"'s "quoted" \ input]'"#;
    for full in [false, true] {
        let (options, _) = invocation_with_ids(&wf["jobs"]["pytest"], full, encoded);
        let parsed = shlex::split(&options).expect("valid pytest option quoting");
        let deselected: Vec<_> = parsed
            .iter()
            .filter_map(|arg| arg.strip_prefix("--deselect="))
            .collect();
        assert_eq!(deselected, ids, "full={full}: {options}");
    }
}

/// Both pytest jobs use the suite tier from select, including the scheduled baseline.
#[test]
fn test_ci_uses_affected_on_every_non_full_event_and_runs_scheduled_baselines() {
    let wf = workflow();
    assert!(wf["on"].is_object());
    for event in ["push", "merge_group", "schedule", "workflow_dispatch"] {
        assert!(wf["on"].get(event).is_some(), "missing {event} trigger");
    }
    let general = &wf["jobs"]["pytest"];
    let postgres = &wf["jobs"]["pytest-postgres"];
    let postgres_step = steps(postgres)
        .into_iter()
        .find(|step| {
            step["name"]
                .as_str()
                .is_some_and(|name| name.starts_with("pytest ("))
        })
        .unwrap();
    let sources = postgres_step["with"]["command"]
        .as_str()
        .unwrap()
        .lines()
        .find(|line| line.contains("printf '%s\\n' tests/test_keeper_*.py"))
        .unwrap();
    for path in [
        "tests/test_projector_ddl.py",
        "tests/test_worker_claim.py",
        "tests/test_claim_parity_dispatch.py",
    ] {
        assert!(
            sources.split_whitespace().any(|word| word == path),
            "{path}"
        );
    }
    let general_test = "tests/test_split_ci_test_affected_tests.py";
    let keeper_tests = [
        "tests/test_keeper_pg_unit.py",
        "tests/test_keeper_pg_parity.py",
        "tests/test_keeper_pg_copy.py",
        "tests/test_projector_ddl.py",
        "tests/test_worker_claim.py",
        "tests/test_claim_parity_dispatch.py",
        "tests/test_go_row_check.py",
    ];
    let base = ["tools/affected_tests.py", "--base", "fixture-base"];
    let run = ["--run", "-n", "auto", "--maxfail", "10"];

    let (options, args) = invocation(general, false);
    assert!(options.is_empty());
    assert_eq!(args[..3], base);
    assert_eq!(
        args[3..8],
        [
            "--local",
            "--files-only",
            "--keep-local-bound",
            "--skip-postgres",
            "--within"
        ]
    );
    assert!(args.iter().any(|arg| arg == general_test));
    assert!(keeper_tests
        .iter()
        .all(|test| !args.iter().any(|arg| arg == test)));
    assert_eq!(args[args.len() - run.len()..], run);

    let (options, args) = invocation(general, true);
    let expected = base
        .into_iter()
        .chain(["--full"])
        .chain(run)
        .chain(["--require-tests"]);
    assert!(args.iter().map(String::as_str).eq(expected));
    assert!(options
        .split_whitespace()
        .any(|arg| arg == "--ignore=tests/contract"));
    for test in keeper_tests {
        assert!(options
            .split_whitespace()
            .any(|arg| arg.strip_prefix("--ignore=") == Some(test)));
    }

    for full in [false, true] {
        let (_, args) = invocation(postgres, full);
        assert_eq!(args[..3], base);
        let request = &args[3..];
        let within = if full {
            assert_eq!(request[0], "--full");
            &request[1..]
        } else {
            request
        };
        assert_eq!(within[..2], ["--within", "tests/contract"]);
        for test in keeper_tests {
            assert!(within.iter().any(|arg| arg == test), "{test}");
        }
        assert!(!within.iter().any(|arg| arg == general_test));
        let tail = run
            .into_iter()
            .chain(full.then_some("--require-tests"))
            .collect::<Vec<_>>();
        assert_eq!(within[within.len() - tail.len()..], tail);
    }
}

/// Selection uses Rust and the job verdict uses the policy from the comparison base.
#[test]
fn workflow_selects_with_rust_and_gates_from_base() {
    let wf = super::workflow();
    let select = super::steps(&wf["jobs"]["select"])
        .into_iter()
        .find(|step| step["id"] == "sel")
        .unwrap();
    let select = select["run"].as_str().unwrap();
    assert!(
        select.contains(r#"args=(--event "${{ github.event_name }}""#)
            && select.contains(r#"-- ci select "${args[@]}""#),
        "event-based selection must receive the event that triggered the workflow"
    );
    assert!(select.contains("ci reuse-full"));
    for job in ["rust-windows", "rust-windows-core"] {
        assert!(wf["jobs"][job]["if"]
            .as_str()
            .unwrap()
            .contains("outputs.windows-required == 'true'"));
    }
    let gate = super::steps(&wf["jobs"]["ci-gate"]);
    for job in ["select", "ci-gate"] {
        assert!(super::steps(&wf["jobs"][job]).iter().any(|step| {
            step["uses"] == super::SETUP && step["with"]["configure-cache"] == "false"
        }));
    }
    let base = gate
        .iter()
        .find(|step| step["name"] == "Build the base CI policy")
        .unwrap();
    assert!(base["run"]
        .as_str()
        .unwrap()
        .contains("git archive \"$BASE_SHA\""));
    assert!(base["env"]["BASE_SHA"]
        .as_str()
        .unwrap()
        .contains("merge_group.base_sha"));
    let verdict = gate.iter().find(|step| step["name"] == "Gate").unwrap();
    assert!(verdict["run"]
        .as_str()
        .unwrap()
        .contains("\"$CI_BASE_POLICY\" ci gate"));
    assert!(verdict["env"]["BASE_SHA"]
        .as_str()
        .unwrap()
        .contains("pull_request.base.sha"));
}

#[test]
fn landing_journal_fixture_reports_when_postgres_is_unconfigured() {
    let check = |dsn: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command
            .args(["ci", "check-pg-fixture"])
            .env_remove("PG_DSN");
        if let Some(dsn) = dsn {
            command.env("PG_DSN", dsn);
        }
        command.status().unwrap().code()
    };
    assert_eq!(check(None), Some(77));
    assert_eq!(check(Some("")), Some(77));
    assert_eq!(check(Some("postgresql://example.invalid/fixture")), Some(0));
}

/// Run the timing selection of the workflow against one landed run whose PostgreSQL shards are `present` of `total`.
/// Returns the published PostgreSQL timings, or nothing when the step names no artifact. The step runs on Linux
/// and calls its `timeout`.
#[cfg(target_os = "linux")]
fn published_postgres_timings(present: usize, total: usize) -> Option<Value> {
    let wf = super::workflow();
    let name = "Select timings from the latest green full run landed on main";
    let script = super::step_named(&wf["jobs"]["select"], name).unwrap()["run"].clone();
    let temp = tempfile::tempdir().unwrap();
    let (bin, shards) = (temp.path().join("bin"), temp.path().join("shards"));
    std::fs::create_dir(&bin).unwrap();
    for (suite, present, total) in [("general", 4, 4), ("postgres", present, total)] {
        for shard in 0..present {
            let dir = shards.join(format!("pytest-durations-{suite}-2-{shard}-of-{total}"));
            std::fs::create_dir_all(&dir).unwrap();
            let timing = json!({ format!("tests/test_{suite}.py::test_{shard}"): shard + 1 });
            std::fs::write(dir.join("pytest-durations.json"), timing.to_string()).unwrap();
        }
    }
    let gh = r#"#!/bin/bash
if [ $# = 0 ]; then exit 0; fi
if [ "$1" = api ]; then printf '7\t2\tlanded\n'; else cp -r "$SHARDS"/. "${@: -1}"; fi
"#;
    for (tool, body) in [("gh", gh), ("git", "#!/bin/bash\nexit 0\n")] {
        pg_worker_core::executable_test_support::write_ready_script(&bin, tool, body);
    }
    let output = temp.path().join("output");
    std::fs::write(&output, "").unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let result = Command::new("bash")
        .args(["-c", script.as_str().unwrap()])
        .env("PATH", path)
        .env("SHARDS", &shards)
        .env("RUNNER_TEMP", temp.path())
        .env("DEFAULT_BRANCH", "main")
        .env("GITHUB_REPOSITORY", "owner/repo")
        .env("GITHUB_RUN_ATTEMPT", "1")
        .env("GITHUB_OUTPUT", &output)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let named = std::fs::read_to_string(&output).unwrap();
    if named.is_empty() {
        return None;
    }
    assert_eq!(named, "artifact=pytest-durations-pin-1\n");
    let pin = temp
        .path()
        .join("pytest-durations-pin/pytest-durations-postgres.json");
    Some(serde_json::from_slice(&std::fs::read(pin).unwrap()).unwrap())
}

/// A run split as the full matrix is split supplies the weights of every PostgreSQL shard; a missing shard supplies none.
#[cfg(target_os = "linux")]
#[test]
fn six_postgres_shards_publish_their_timings() {
    let pin = published_postgres_timings(6, 6).expect("six complete shards publish a pin");
    let expected: serde_json::Map<_, _> = (0..6)
        .map(|shard| {
            (
                format!("tests/test_postgres.py::test_{shard}"),
                json!(shard + 1),
            )
        })
        .collect();
    assert_eq!(pin, Value::Object(expected));
    assert_eq!(published_postgres_timings(5, 6), None);
}
