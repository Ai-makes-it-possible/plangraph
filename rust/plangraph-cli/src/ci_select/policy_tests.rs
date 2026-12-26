use serde::Deserialize;
use serde_json::{json, Value};

use super::{evidence, gate, selection};

/// A manually dispatched workflow retains the caller's explicit full selection.
#[test]
fn review_regression_ci_full_on_an_explicit_event() {
    let argv = [
        "--full",
        "--event",
        "workflow_dispatch",
        "--head-ref",
        "refs/heads/feature",
    ]
    .map(str::to_owned);
    let args = super::args::Args::parse(&argv, &["full"], &["event", "head-ref"]).unwrap();
    assert_eq!(
        super::command::selection_mode(&args, args.candidate().unwrap()),
        (true, false)
    );
}

#[test]
fn ci_select_always_job_list_has_all_four_policy_checks() {
    assert_eq!(
        gate::ALWAYS,
        ["scrub", "file-size", "new-code-lang", "changelog-docs"]
    );
}

/// Build a successful workflow needs record with selected jobs supplied separately.
fn needs(outputs: Value, jobs: &[&str]) -> Value {
    let mut needs = json!({"select": {"result": "success", "outputs": outputs}});
    for job in gate::ALWAYS.into_iter().chain(jobs.iter().copied()) {
        needs[job] = json!({"result": "success"});
    }
    needs
}

/// Compare the saved Python decisions without requiring the pre-port Git history.
#[test]
fn ci_select_selection_golden() {
    #[derive(Deserialize)]
    struct Golden {
        paths: Vec<(String, [bool; 7])>,
    }
    let archive = include_bytes!("selection-golden.zip");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(archive)).unwrap();
    let fixture: Golden =
        serde_json::from_reader(archive.by_name("selection.json").unwrap()).unwrap();
    assert_eq!(fixture.paths.len(), 5671);
    for (path, mut expected) in fixture.paths {
        if matches!(
            path.as_str(),
            "deploy/omniroute/clients/models.md"
                | "deploy/omniroute/README.md" // The central gateway cutover test reads this guide.
                | "deploy/README.md" // The render file hygiene test reads this guide.
                | "docs/specs/TRAIN-SELECTION-MODEL.tree.tsv"
                | "AGENTS.md"
                | "skills/fleet-handoff/SKILL.md"
                | "skills/batch-writer/references/procedures.md"
                | "skills/plangraph-planning/references/task-contract.md"
                | "src/plangraph/review/writer_brief.md"
                | "tools/affected_tests.py"
                | "tools/merge_batch_plan.py"
                | ".github/actions/fleet-helper/action.yml"
                | "README.md"
                | "catalog/ai-registry.json"
                | "catalog/ai-registry.schema.json"
                | "changelog.d/MCP-SPAWNER-PROJECT-SERVER.md"
                | "deploy/omniroute/clients/litellm/config.yaml"
                | "deploy/omniroute/combos.json"
                | "docs/ci-gate.md"
                | "docs/SPAWNER.md"
                | "docs/operations/spawner-prompt-rules.md"
                | "docs/contract/keeper-contract-v1-routes.md"
                | "docs/native-codex-writer.md"
                | "docs/operations/spawner-card-routing.md"
                | "docs/operations/spawner-disk-admission.md"
                | "docs/spawner-operations.md"
                | "src/plangraph/config/improve_protected_paths.json"
                | "src/plangraph/fleet_sync/__main__.py"
                | "src/plangraph/fleet_sync/genconfig.py"
                | "tests/_split_ci_environment.py"
                | "tests/merge_batch_env.py"
                | "tests/test_spawner_overflow.py"
                // The replay of the queue's database partition names this file.
                | "tests/test_host_online_install.py"
                | "tests/test_fleet_snapshot.py"
                | "tests/fixtures/go_row_prefixes.json"
                | "tools/sync-openhands-profiles.py"
                // The detached HEAD audit tests of pg-hook install and run these.
                | "src/plangraph/fleet_sync/drift.py"
                | "src/plangraph/fleet_sync/head_audit.py"
                // Paired native review routing imports the planner's seat family lookup.
                | "src/plangraph/planner/seats.py"
                // GO verifier tests exercise the Keeper run and waiver adapters.
                | "src/plangraph/keeper/store_runs.py"
                | "src/plangraph/keeper/store_waiver.py"
                // Apply-batch dry-run uses these Python policy and transport modules.
                | "src/plangraph/keeper/api.py"
                | "src/plangraph/keeper/store_create.py"
                | "src/plangraph/keeper/store_input.py"
                | "src/plangraph/keeper/store_tiers.py"
                | "examples/batch/demo-source.md"
                | "tools/apply_batch.py"
                | "tools/apply_batch_atomic.py"
                | "tools/apply_batch_transport.py"
                // Tests of the page and its publisher read these files.
                | "docs/keeper-operations.md"
                | "deploy/keeper-proxy/README.md"
                | "docs/contract/keeper-contract-v1.json"
                | "src/plangraph/web/page_boot.js"
                | "src/plangraph/web/page_graph_ext.js"
                | "src/plangraph/web/page_store.js"
                | "src/plangraph/web/page_stamp.js"
                | "src/plangraph/web/page_template.html"
                | "tests/browser/assets/LICENSE.md"
                | "tests/browser/assets/elk.bundled.js"
                | "vendor/LICENSE.cytoscape"
                | "vendor/cytoscape.min.js"
                // plangraph-cli devstack_script runs the dev stack script.
                | "tools/devstack.sh"
                // The fleet launcher test runs the guard wrapper.
                | "tools/hooks/ctx_guard_session.py"
        ) {
            // These paths gained Rust coverage after the Python snapshot.
            expected[2] = true;
        }
        // The interface's column stands before "full": set for a full row, its workflow and the
        // files its tests read.
        let ui = matches!(
            path.as_str(),
            ".github/workflows/tests.yml"
                | "src/plangraph/web/agents_schema.json"
                | "tools/new_code_allowlist.txt"
        );
        let mut row = expected.to_vec();
        row.insert(6, expected[6] || ui);
        assert_eq!(
            selection::select(std::slice::from_ref(&path))[..],
            row[..],
            "{path}"
        );
    }
}

/// Cover path classes and mixed diffs that a per-path golden test cannot exercise.
#[test]
fn ci_select_mixed_paths() {
    for (files, expected) in [
        (vec![], [true; 8]),
        (vec!["docs/change.md"], [false; 8]),
        (vec!["rust/pg-worker/README.md"], [false; 8]),
        (
            vec!["skills/fix/SKILL.md"],
            [true, false, false, false, false, false, false, false],
        ),
        (
            vec!["skills/fix/evals/evals.json", "docs/change.md"],
            [true, false, false, false, false, false, false, false],
        ),
        (
            vec!["skills/fix/evals/evals.json", "src/module.py"],
            [true; 8],
        ),
        (
            vec![".github/workflows/tests.yml"],
            [true, false, true, false, false, false, true, false],
        ),
        (
            vec![".github/workflows/tests.yml", "docs/change.md"],
            [true; 8],
        ),
        (
            vec!["./docs\\schemas\\config.json"],
            [false, false, true, false, false, false, false, false],
        ),
        (
            vec!["rust/worker/src/main.rs"],
            [true, true, false, true, false, false, false, false],
        ),
        (
            vec!["rust/spikes/temporal-spike/src/main.rs"],
            [true, true, false, false, true, false, false, false],
        ),
        (
            vec!["rust/worker-core/src/lib.rs"],
            [true, true, true, true, false, false, false, false],
        ),
        (vec!["unknown", "docs/change.md"], [true; 8]),
    ] {
        let files = files.into_iter().map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(selection::select(&files), expected, "{files:?}");
    }
    assert_eq!(
        selection::budget(None, [true; 8]),
        [true, false, true, false, false, false, false, false]
    );
}

/// Require selected suites and fast jobs while accepting full CI without a Windows job.
#[test]
fn ci_select_gate_requires_linux_archive_for_full_rust() {
    let mut needs = needs(json!({"full": "true"}), &selection::SUITES);
    needs["postgres-fixtures"] = json!({"result": "success"});
    needs["rust-postgres"] = json!({"result": "success"});
    assert_eq!(
        gate::problems(&needs, true, "pull_request"),
        ["rust-test: missing"]
    );
    needs["rust-test"] = json!({"result": "success"});
    assert!(gate::problems(&needs, true, "pull_request").is_empty());
    for (job, result) in [
        ("scrub", "skipped"),
        ("pytest", "failure"),
        ("new-code-lang", "cancelled"),
    ] {
        let mut failed = needs.clone();
        failed[job]["result"] = json!(result);
        assert_eq!(
            gate::problems(&failed, true, "pull_request"),
            [format!("{job}: {result}")]
        );
    }
    needs["select"]["outputs"]["affected"] = json!("true");
    needs.as_object_mut().unwrap().remove("rust-test");
    assert!(gate::problems(&needs, false, "pull_request").is_empty());
}

/// The gate for the PostgreSQL fixture job of a run whose shards are green: `full`, `affected`, whether
/// PostgreSQL is selected, and how the fixture job ended.
fn postgres_fixture_problems(
    full: bool,
    affected: bool,
    selected: bool,
    result: Option<&str>,
) -> Vec<String> {
    let mut outputs = json!({"full": full.to_string()});
    for suite in selection::SUITES {
        outputs[suite] = json!(full.to_string());
    }
    outputs["pytest-postgres"] = json!(selected.to_string());
    if affected {
        outputs["affected"] = json!("true");
    }
    let mut needs = needs(outputs, &selection::SUITES);
    needs["rust-test"] = json!({"result": "success"});
    needs["rust-postgres"] = json!({"result": "success"});
    if let Some(result) = result {
        needs["postgres-fixtures"] = json!({"result": result});
    }
    gate::problems(&needs, full, "pull_request")
}

/// Every form of a run that selects PostgreSQL: full, pull request, and affected.
fn selected_postgres_runs_fail_with(result: Option<&str>) {
    let expected = format!("postgres-fixtures: {}", result.unwrap_or("missing"));
    for (full, affected) in [(true, false), (false, false), (false, true)] {
        assert_eq!(
            postgres_fixture_problems(full, affected, true, result),
            [expected.as_str()],
            "full {full} affected {affected}"
        );
    }
}

#[test]
fn ci_select_gate_is_red_when_the_postgres_fixtures_failed() {
    selected_postgres_runs_fail_with(Some("failure"));
}

#[test]
fn ci_select_gate_is_red_when_the_postgres_fixtures_were_cancelled() {
    selected_postgres_runs_fail_with(Some("cancelled"));
}

#[test]
fn ci_select_gate_is_red_when_the_postgres_fixtures_were_skipped() {
    selected_postgres_runs_fail_with(Some("skipped"));
}

#[test]
fn ci_select_gate_is_red_when_the_postgres_fixtures_are_missing() {
    selected_postgres_runs_fail_with(None);
}

#[test]
fn ci_select_gate_accepts_green_or_unselected_postgres_fixtures() {
    for (full, affected) in [(true, false), (false, false), (false, true)] {
        assert!(postgres_fixture_problems(full, affected, true, Some("success")).is_empty());
    }
    for affected in [false, true] {
        assert!(postgres_fixture_problems(false, affected, false, Some("skipped")).is_empty());
    }
}

/// Reused runs still require today's fast checks.
#[test]
fn ci_select_gate_reuse_and_duplicates() {
    let mut outputs = json!({
        "full": "true", "tested": "true",
        "evidence": format!("1 attempt 7 workflow {}", "a".repeat(40)),
    });
    for job in selection::SUITES {
        outputs[job] = json!("false");
    }
    let mut needs = needs(outputs, &[]);
    assert!(gate::problems(&needs, true, "pull_request").is_empty());
    needs["file-size"]["result"] = json!("failure");
    assert_eq!(
        gate::problems(&needs, true, "pull_request"),
        ["file-size: failure"]
    );
    needs["select"]["outputs"]["duplicate"] = json!("success");
    assert!(gate::problems(&needs, true, "pull_request").is_empty());
    needs["select"]["outputs"]["duplicate"] = json!("failure");
    assert_eq!(
        gate::problems(&needs, true, "pull_request"),
        ["ci-gate: the completed full run of this pull request and head failed"]
    );
    assert_eq!(
        gate::problems(&json!({}), true, "pull_request"),
        ["select: missing"]
    );
    assert_eq!(
        gate::problems(
            &json!({"select": {"result": "skipped"}}),
            false,
            "pull_request"
        ),
        ["select: skipped"]
    );
}

/// Check which events and labels require full candidate coverage.
#[test]
fn ci_select_full_candidate() {
    let full = [json!("ci-full")];
    let part = [json!("ci-full"), json!("land-part")];
    for (event, base, head, labels, expected) in [
        ("pull_request", "main", "land/train-a", &[][..], true),
        ("pull_request", "main", "batch/a", &[][..], false),
        ("pull_request", "main", "lane/a", &[][..], false),
        ("pull_request", "main", "batch/a", &full, true),
        ("pull_request", "main", "batch/a", &part, false),
        ("pull_request", "main", "land/train-a", &part, false),
        ("pull_request", "alpha", "batch/a", &full, false),
        ("push", "main", "land/train-a", &full, false),
        ("merge_group", "main", "land/train-a", &full, false),
        ("schedule", "main", "main", &[], true),
        ("workflow_dispatch", "", "train/a", &[][..], true),
        ("workflow_dispatch", "", "batch/a", &[][..], true),
        ("workflow_dispatch", "", "land/train-a", &[][..], true),
        ("workflow_dispatch", "", "main", &[][..], false),
    ] {
        assert_eq!(
            gate::full_required(event, base, head, labels),
            expected,
            "{event} {base} {head}"
        );
    }
    let mut needs = needs(json!({"full": "false"}), &selection::SUITES);
    for job in ["rust-test", "postgres-fixtures", "rust-postgres"] {
        needs[job] = json!({"result": "success"});
    }
    assert_eq!(
        gate::problems(&needs, true, "pull_request"),
        ["select: merge candidate ran the affected selection, not the full suite"]
    );
}

/// Trust the newest authorization only if the corresponding full run proved the same tree.
#[test]
fn ci_select_landing_and_duplicate_evidence() {
    let tree = "a".repeat(40);
    let full = evidence::describe("100", "2", &tree, &tree).unwrap();
    let auth = json!({"id": 3, "context": "land-auth", "creator": {"id": 12}, "state": "success", "description": "attempt example evidence run 100 attempt 2"});
    let built = json!({"id": 4, "context": "ci-full", "state": "success", "description": full});
    assert_eq!(
        evidence::landing(&[auth.clone(), built.clone()], &tree, 12).as_deref(),
        Some("100 attempt 2")
    );
    assert!(evidence::landing(&[auth.clone(), built.clone()], &tree, 13).is_none());
    assert!(evidence::landing(&[auth.clone(), built.clone()], &"b".repeat(40), 12).is_none());
    assert!(evidence::landing(&[auth.clone(), built.clone()], &tree, 0).is_none());
    assert!(evidence::landing(&[], &tree, 12).is_none());
    assert!(evidence::landing(std::slice::from_ref(&auth), &tree, 12).is_none());
    for (status, field, value) in [
        (
            1,
            "description",
            json!(format!("run 101 attempt 2 tree {tree}")),
        ),
        (
            1,
            "description",
            json!(format!("run 100 attempt 3 tree {tree}")),
        ),
        (1, "state", json!("failure")),
        (0, "description", json!("approved")),
        (0, "state", json!("pending")),
        (0, "state", json!("failure")),
    ] {
        let mut statuses = [auth.clone(), built.clone()];
        statuses[status][field] = value;
        assert!(
            evidence::landing(&statuses, &tree, 12).is_none(),
            "{statuses:?}"
        );
    }
    assert!(evidence::describe("100", "2", &tree, "").is_none());
    let mut refused = auth.clone();
    refused["id"] = json!(5);
    refused["state"] = json!("failure");
    assert!(evidence::landing(&[auth, built, refused], &tree, 12).is_none());
    let statuses = [json!({"context": "train-ci", "state": "success",
        "creator": {"login": "github-actions[bot]"}, "description": format!("{tree} pr 37 run 12 attempt 1")})];
    let runs = json!({"workflow_runs": [{"id": 12, "head_sha": tree, "event": "pull_request",
        "status": "completed", "conclusion": "success", "run_attempt": 1}]});
    assert_eq!(
        evidence::duplicate(&statuses, &runs, &tree, &tree, 37, 15),
        Some("success")
    );
    for (runs, head, pr, run) in [
        (&Value::Null, tree.as_str(), 37, 15),
        (&runs, "wrong head", 37, 15),
        (&runs, tree.as_str(), 37, 12),
        (&runs, tree.as_str(), 36, 15),
    ] {
        assert_eq!(
            evidence::duplicate(&statuses, runs, head, &tree, pr, run),
            None
        );
    }
}

/// Replay the old gate's tests, with the approved removal of the Windows requirement.
#[test]
fn ci_select_gate_golden() {
    let cases: Vec<(Value, bool, Vec<String>)> =
        serde_json::from_str(include_str!("gate-golden.json")).unwrap();
    assert!(cases.len() > 15);
    for (mut needs, full, problems) in cases {
        // The old gate knew no keeper parity job; `rust_postgres_tests` judges it.
        needs["rust-postgres"] = json!({"result": "success"});
        assert_eq!(
            gate::problems(&needs, full, "pull_request"),
            problems,
            "{needs}"
        );
    }
}

/// Paths pinned by the toolchain and browser workflow tests continue to start their jobs.
#[test]
fn ci_select_temporal_and_browser_paths() {
    for path in [
        "rust/pg-spawnd/src/bin/ci-temporal.rs",
        "rust/pg-spawnd/Cargo.toml",
        "rust/Cargo.toml",
        "rust/Cargo.lock",
    ] {
        assert!(selection::select(&[path.into()])[3], "{path}");
    }
    for path in [
        "src/plangraph/web/app.js",
        "tests/browser/test_ui.py",
        "requirements-ci.txt",
        "vendor/htmx.js",
        "tests/conftest.py",
        "pyproject.toml",
        "src/plangraph/render.py",
    ] {
        assert!(selection::select(&[path.into()])[5], "{path}");
    }
    assert!(!selection::select(&["src/plangraph/keeper/store.py".into()])[5]);
    let mut needs = needs(json!({"full": "true"}), &selection::SUITES);
    for job in ["rust-test", "postgres-fixtures", "rust-postgres"] {
        needs[job] = json!({"result": "success"});
    }
    needs["browser"]["result"] = json!("failure");
    assert_eq!(
        gate::problems(&needs, true, "pull_request"),
        ["browser: failure"]
    );
}
