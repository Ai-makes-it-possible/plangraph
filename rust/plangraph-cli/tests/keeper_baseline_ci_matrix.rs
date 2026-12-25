//! The keeper report parity job of the workflow and its entry in the landing matrix.
use saphyr::{LoadableYamlNode, Yaml};
use std::collections::BTreeMap;

const JOB: &str = "rust-postgres";
const WORKFLOW: &str = include_str!("../../../.github/workflows/tests.yml");
const MATRIX: &str = include_str!("../../../deploy/ci-watch/matrix.toml");

/// The text of a mapping entry.
fn text<'a>(node: &'a Yaml<'a>, key: &str) -> &'a str {
    node.as_mapping_get(key)
        .and_then(Yaml::as_str)
        .unwrap_or_else(|| panic!("{key} is missing"))
}

#[test]
fn keeper_postgres_job_matches_workflow_and_landing_matrix() {
    let docs = Yaml::load_from_str(WORKFLOW).unwrap();
    let jobs = docs[0].as_mapping_get("jobs").unwrap();
    let job = jobs.as_mapping_get(JOB).expect("the parity job");
    let name = text(job, "name");

    let tiers: BTreeMap<String, BTreeMap<String, String>> = toml::from_str(MATRIX).unwrap();
    for tier in ["self", "hosted"] {
        assert_eq!(
            tiers[tier].get(name).map(String::as_str),
            Some(JOB),
            "{tier}"
        );
    }

    let gate = jobs.as_mapping_get("ci-gate").unwrap();
    let needs = gate.as_mapping_get("needs").unwrap().as_sequence().unwrap();
    assert!(needs.iter().any(|need| need.as_str() == Some(JOB)));

    let selected = text(job, "if");
    for part in [
        "needs.select.outputs.pytest-postgres == 'true'",
        "needs.select.outputs.rust == 'true'",
    ] {
        assert!(selected.contains(part), "{part}: {selected}");
    }

    assert!(job
        .as_mapping_get("services")
        .unwrap()
        .as_mapping_get("postgres")
        .is_some());
    let steps = job.as_mapping_get("steps").unwrap().as_sequence().unwrap();
    let commands: Vec<&str> = steps
        .iter()
        .filter_map(|step| {
            step.as_mapping_get("with")?
                .as_mapping_get("command")?
                .as_str()
        })
        .collect();
    let parity = commands
        .iter()
        .find(|command| command.contains("-p pg-telemetry"))
        .expect("the parity command");
    for part in [
        "PG_TELEMETRY_TEST_DSN=\"$PG_DSN\"",
        "--test postgres",
        "--ignored",
        "keeper_queries_share_the_full_graph_and_report_unknown_idle ... ok",
        "history::keeper_history_matches_the_reference_by_key ... ok",
        "--test github_ingest",
        "test refresh_is_attempt_complete_atomic_and_idempotent ... ok",
        "test views::baseline_views_bind_heads_selection_and_landing_evidence ... ok",
    ] {
        assert!(parity.contains(part), "{part}: {parity}");
    }
}

#[test]
fn the_select_job_publishes_its_result_for_each_run_attempt() {
    let docs = Yaml::load_from_str(WORKFLOW).unwrap();
    let steps = docs[0]["jobs"]["select"]["steps"].as_sequence().unwrap();
    let upload = steps
        .iter()
        .filter_map(|step| step.as_mapping_get("with"))
        .find(|with| {
            with.as_mapping_get("name").and_then(Yaml::as_str)
                == Some("ci-select-attempt-${{ github.run_attempt }}")
        })
        .expect("the selection artifact");
    assert!(text(upload, "path").ends_with("/selection.json"));
    assert!(steps.iter().any(|step| {
        step.as_mapping_get("env")
            .and_then(|env| env.as_mapping_get("SELECTION"))
            .and_then(Yaml::as_str)
            == Some("${{ toJSON(steps.sel.outputs) }}")
    }));
}
