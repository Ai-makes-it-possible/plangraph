//! The draft shortcut and description check must never supply the required check.

use saphyr::{LoadableYamlNode, Yaml};

const METADATA: &str = "github.event_name == 'pull_request' && github.event.action == 'edited' && !github.event.changes.base && (github.event.changes.body || github.event.changes.title)";
const DRAFT: &str = "github.event_name == 'pull_request' && github.event.pull_request.draft && startsWith(github.head_ref, 'lane/') && github.event.pull_request.base.ref != 'main' && !github.event.changes.base";

/// Retrieve a scalar field with a diagnostic for absent wiring.
fn field<'a>(node: &'a Yaml<'_>, key: &str) -> &'a str {
    node[key]
        .as_str()
        .unwrap_or_else(|| panic!("missing {key}"))
}

/// Evaluate the conjunction of its supported terms against each pull-request fixture.
fn shortcuts_draft(expression: &str, draft: bool, base: &str, head: &str) -> bool {
    expression.split(" && ").all(|term| match term {
        "github.event_name == 'pull_request'" | "!github.event.changes.base" => true,
        "github.event.pull_request.draft" => draft,
        "startsWith(github.head_ref, 'lane/')" => head.starts_with("lane/"),
        "github.event.pull_request.base.ref != 'main'" => base != "main",
        other => panic!("unrecognized draft shortcut term: {other}"),
    })
}

/// Main-bound drafts select the real jobs, and every zero-test path uses the side check.
#[test]
fn draft_lane_test_proof_depends_on_base_and_ready_state() {
    let workflows =
        Yaml::load_from_str(include_str!("../../../../.github/workflows/tests.yml")).unwrap();
    let workflow = &workflows[0];
    let jobs = &workflow["jobs"];
    let gate = &jobs["ci-gate"];
    let expr = |body: &str| format!("${{{{ {body} }}}}");
    let suites = expr(&format!("!({DRAFT}) && !({METADATA})"));
    let select_condition = field(&jobs["select"], "if");
    assert_eq!(select_condition, suites);
    let (draft_shortcut, _) = select_condition
        .strip_prefix("${{ !(")
        .unwrap()
        .split_once(") && !(")
        .unwrap();
    for (draft, base, head, shortcut) in [
        (true, "main", "lane/example", false),
        (true, "alpha", "lane/example", true),
        (false, "alpha", "lane/example", false),
        (true, "alpha", "batch/example", false),
    ] {
        assert_eq!(shortcuts_draft(draft_shortcut, draft, base, head), shortcut);
    }
    assert_eq!(field(gate, "if"), expr("always()"));
    assert_eq!(
        field(gate, "name"),
        expr("needs.select.result == 'skipped' && 'ci-pr-description' || 'ci-gate'")
    );
    assert!(field(workflow, "run-name").contains(&format!("({METADATA}) || ({DRAFT})")));
    assert!(field(workflow, "run-name").contains("format('PR metadata check {0}', github.run_id)"));

    let steps = gate["steps"].as_sequence().unwrap();
    let step = |key: &str, value: &str| {
        steps
            .iter()
            .find(|step| step.as_mapping_get(key).and_then(Yaml::as_str) == Some(value))
            .unwrap()
    };
    assert_eq!(field(step("name", "Gate"), "if"), suites);
    assert_eq!(
        field(step("name", "Gate (jobs added beside the suites)"), "if"),
        suites
    );
    let policy_or_suites = format!("needs.select.result != 'skipped' || ({METADATA})");
    assert_eq!(
        field(step("uses", "actions/checkout@v4"), "if"),
        expr(&policy_or_suites)
    );
    assert_eq!(
        field(step("name", "Commit trailers"), "if"),
        expr(&format!("always() && (github.event_name == 'pull_request' || github.event_name == 'push') && needs.select.result == 'skipped' && ({METADATA})"))
    );
    assert_eq!(
        field(step("name", "Draft lane without test proof"), "if"),
        expr(&format!(
            "needs.select.result == 'skipped' && !({METADATA})"
        ))
    );
    let triggers = workflow["on"]["pull_request"]["types"]
        .as_sequence()
        .unwrap();
    for event in ["synchronize", "ready_for_review"] {
        assert!(triggers.iter().any(|action| action.as_str() == Some(event)));
    }
    let group = &workflow["concurrency"];
    assert!(field(group, "cancel-in-progress").contains("github.event.action != 'labeled'"));
    assert!(field(group, "cancel-in-progress").contains(&format!("!({METADATA})")));
    assert!(field(group, "group").contains(&format!("|| ({METADATA})")));
    assert!(field(group, "group").contains("&& github.run_id || 'pr'"));
}
