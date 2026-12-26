use super::{selector_replay, workflow, Path};

/// Only an opted-in main dispatch starts the entire baseline, including Windows.
#[test]
fn main_dispatch_can_request_the_scheduled_suite_set() {
    let wf = workflow();
    let option = &wf["on"]["workflow_dispatch"]["inputs"]["full"];
    assert_eq!(option["type"], "boolean");
    assert_eq!(option["default"], false);
    for job in ["rust-windows", "rust-windows-core"] {
        let condition = wf["jobs"][job]["if"].as_str().unwrap();
        assert!(condition.contains(concat!(
            "github.ref == 'refs/heads/main' && (github.event_name == 'schedule'",
            " || (github.event_name == 'workflow_dispatch' && inputs.full))"
        )));
    }
    let source =
        std::fs::read_to_string(super::super::root().join(".github/workflows/tests.yml")).unwrap();
    let selector = selector_replay::selector(&source);
    let cli = Path::new(env!("CARGO_BIN_EXE_plangraph"));
    let dispatch = |branch, requested| {
        selector_replay::replay_with(
            &selector,
            cli,
            "workflow_dispatch",
            branch,
            "guide.md",
            &[("MAIN_FULL", requested)],
        )
        .0
    };
    let full = dispatch("main", "true");
    selector_replay::assert_fresh_full(&full);
    assert_eq!(full["windows-required"], "true");
    for output in [dispatch("main", "false"), dispatch("batch/fixture", "true")] {
        assert_ne!(
            output.get("windows-required").map(String::as_str),
            Some("true")
        );
    }
}
