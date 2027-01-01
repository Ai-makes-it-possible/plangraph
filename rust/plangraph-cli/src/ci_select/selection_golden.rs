// The selector replay retains the recorded non-UI suite decisions.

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
                | "docs/ui/VIEWS.md"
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
                // The keeper route check reads today's route tables in its tests.
                | "src/plangraph/inbox/routes.py"
                | "src/plangraph/keeper/api_routes.py"
        ) {
            // These paths gained Rust coverage after the Python snapshot.
            expected[2] = true;
        }
        // The interface's column stands before "full": set for a full row, its workflow and the
        // files its tests read.
        let ui = path.starts_with("src/plangraph/keeper/")
            || path.starts_with("src/plangraph/fleet_bus/")
            || path.starts_with("src/plangraph/inbox/")
            || matches!(
                path.as_str(),
                ".github/workflows/tests.yml"
                    | "src/plangraph/web/agents_schema.json"
                    | "tools/new_code_allowlist.txt"
                    | "rust/plangraph-cli/Cargo.toml"
                    | "rust/test_support/keeper_postgres.rs"
                    | "rust/test_support/python.rs"
                    | "rust/test_support/cargo_manifest.rs"
                    | "src/plangraph/__init__.py"
                    | "src/plangraph/_loaded_identity.py"
                    | "src/plangraph/views.py"
                    | "src/plangraph/views_graph.py"
                    | "tools/pgtest.py"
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
