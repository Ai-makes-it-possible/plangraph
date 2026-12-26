use super::{gate_command, json, selector_replay, step_named, workflow, Path, Value, SUITES};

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

/// A skip in the Windows suite fails the real gate on both routes to a main baseline.
#[test]
fn main_baseline_gate_requires_windows_even_when_linux_passes() {
    let wf = workflow();
    let gate = step_named(&wf["jobs"]["ci-gate"], "Gate").unwrap();
    assert_eq!(
        gate["env"]["MAIN_FULL"],
        "${{ github.event_name == 'workflow_dispatch' && github.ref == 'refs/heads/main' && inputs.full }}"
    );
    let cli = env!("CARGO_BIN_EXE_plangraph");
    let mut selection = json!({"full": "true", "windows-required": "true"});
    for job in SUITES {
        selection[job] = json!("true");
    }
    for (event, main_full) in [("schedule", "false"), ("workflow_dispatch", "true")] {
        for windows in ["success", "skipped", "missing"] {
            let mut command = gate_command(gate, event, "main", &selection, "success", cli);
            let needs = command
                .get_envs()
                .find_map(|(name, value)| (name == "NEEDS_JSON").then_some(value.unwrap()))
                .unwrap();
            let mut needs: Value = serde_json::from_str(needs.to_str().unwrap()).unwrap();
            if windows == "missing" {
                needs.as_object_mut().unwrap().remove("rust-windows");
            } else {
                needs["rust-windows"]["result"] = json!(windows);
            }
            let output = command
                .env("MAIN_FULL", main_full)
                .env("NEEDS_JSON", needs.to_string())
                .output()
                .unwrap();
            let err = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                output.status.success(),
                windows == "success",
                "{event}: {err}"
            );
            if windows != "success" {
                assert!(
                    err.contains(&format!("rust-windows: {windows}")),
                    "{event}: {err}"
                );
            }
        }
    }
}
