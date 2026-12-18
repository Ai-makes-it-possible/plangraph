use serde_json::Value;

/// Claude's enabled MCP servers must be defined in its repository config.
#[test]
fn enabled_mcp_servers_have_definitions() {
    let settings: Value =
        serde_json::from_str(include_str!("../../../.claude/settings.json")).unwrap();
    let config: Value = serde_json::from_str(include_str!("../../../.mcp.json")).unwrap();
    let definitions = config["mcpServers"].as_object().unwrap();
    for server in settings["enabledMcpjsonServers"].as_array().unwrap() {
        let name = server.as_str().unwrap();
        assert!(definitions.contains_key(name), "missing MCP server {name}");
    }
}

/// Keep the base failure trailer exception in the sole copy of the procedure.
#[test]
fn batch_writer_documents_base_failure_trailers_once() {
    let procedures = include_str!("../../../skills/batch-writer/references/procedures.md");
    assert_eq!(procedures.matches("`Fails-at-Base:").count(), 1);
    assert!(procedures.contains("unless the Run values say otherwise"));
}

/// Both views of the routing gate document the production trajectory multiplier.
#[test]
fn routing_algorithm_scales_the_context_gate() {
    let algorithm = include_str!("../../../docs/operations/spawner-routing-algorithm.md");
    assert!(algorithm.contains("Context >= floor(need_tokens * tau_role)?"));
    assert!(algorithm.contains(
        r"\text{Context}(M) \ge \lfloor\text{need\_tokens} \times \tau_{\text{role}}\rfloor"
    ));
}

/// The work-copy PostgreSQL regressions run with the disposable service in CI.
#[test]
fn postgres_shard_explicitly_selects_work_copy_regressions() {
    let workflow = include_str!("../../../.github/workflows/tests.yml");
    let step = workflow
        .split_once("- name: Work-copy registry on PostgreSQL")
        .unwrap()
        .1
        .split_once("\n      - ")
        .unwrap()
        .0;
    assert!(step.contains("if: matrix.shard == 1"));
    assert!(step.contains("PLANGRAPH_TEST_WORK_COPY_DSN=\"$PG_DSN\""));
    assert!(step.contains("-p pg-worker-core --lib --no-tests=fail"));
    for regression in [
        "alpha_regression_registry_waits_past_sql_timeouts_for_checkout_lock",
        "postgres_tracks_creation_use_removal_and_vanishing_across_connections",
    ] {
        assert!(step.contains(regression));
    }
    assert_eq!(
        workflow.matches("binary(keeper_placement_report)").count(),
        1
    );
}

/// Exercise the dispatch workflow's shell on checkouts with either line ending.
#[cfg(unix)]
#[test]
fn legacy_batch_label_requests_full_ci_for_the_current_head() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let workflow = std::fs::read_to_string(root.join(".github/workflows/batch-full-ci.yml"))
        .unwrap()
        .replace("\r\n", "\n");
    assert!(workflow.contains("pull_request_target:"));
    assert!(workflow.contains("types: [labeled, synchronize]"));
    assert!(workflow.contains("github.event.pull_request.head.repo.full_name == github.repository"));
    assert!(!workflow.contains("uses:"));
    let run = workflow.split_once("        run: |\n").unwrap().1;
    let fake_gh = r#"
      gh() {
        case "$*" in
          "api repos/fixture/project/pulls/12 --jq .head.sha") printf '%s\n' "$CURRENT" ;;
          "run list --repo fixture/project --workflow tests.yml --branch batch/fixture --commit tested --event workflow_dispatch "*) printf '%s\n' "$EXISTING" ;;
          "workflow run tests.yml --repo fixture/project --ref batch/fixture") echo DISPATCHED ;;
          *) return 98 ;;
        esac
      }
    "#;
    for (current, existing, expected) in [
        ("tested", "false", true),
        ("tested", "true", false),
        ("moved", "false", false),
    ] {
        let result = std::process::Command::new("bash")
            .args(["-c", &format!("{fake_gh}\n{run}")])
            .env("REPO", "fixture/project")
            .env("PR", "12")
            .env("BRANCH", "batch/fixture")
            .env("HEAD", "tested")
            .env("CURRENT", current)
            .env("EXISTING", existing)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(
            String::from_utf8_lossy(&result.stdout).contains("DISPATCHED"),
            expected
        );
    }
}
