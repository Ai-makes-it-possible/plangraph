//! Selection and gate verdict of the interface's own checks.

use serde_json::{json, Value};

use super::{gate, selection};

/// The interface's place in a selection; the last place says "full".
const UI: usize = 6;

/// The selection of these changed paths.
fn select(paths: &[&str]) -> [bool; 8] {
    let paths: Vec<_> = paths.iter().map(|path| (*path).to_owned()).collect();
    selection::select(&paths)
}

#[test]
fn ci_select_ui_runs_for_the_interface_and_for_its_own_job() {
    for path in [
        "ui/src/App.tsx",
        "ui/tests/shell.spec.ts",
        "ui/package-lock.json",
        "ui/README.md",
        ".github/workflows/tests.yml",
        "rust/plangraph-cli/src/live_page/web_jail.rs",
        "rust/plangraph-cli/src/live_page/web_ui_check.rs",
        ".github/actions/bounded-step/action.yml",
        "unknown.file",
    ] {
        assert!(select(&[path])[UI], "{path}");
        assert!(select(&["docs/change.md", path])[UI], "{path}");
    }
    assert!(select(&[])[UI]);
}

#[test]
fn ci_select_ui_does_not_run_for_other_code_or_documents() {
    for path in [
        "rust/plangraph-cli/src/lib.rs",
        "docs/change.md",
        "src/plangraph/web/app.js",
        "tests/test_render.py",
        "skills/review/SKILL.md",
        ".github/workflows/ci-queue-support.yml",
    ] {
        assert!(!select(&[path])[UI], "{path}");
    }
}

#[test]
fn ci_select_ui_change_selects_no_other_suite_and_no_local_run() {
    let only = [false, false, false, false, false, false, true, false];
    assert_eq!(select(&["ui/src/App.tsx"]), only);
    let paths = ["ui/src/App.tsx".to_owned()];
    assert!(!selection::budget(Some(&paths), only)[UI]);
    assert!(!selection::budget(None, [true; 8])[UI]);
}

/// Every job green, with the interface selected or not and its job ending as given.
fn needs(full: bool, selected: bool, result: Option<&str>) -> Value {
    let mut outputs = json!({"full": full.to_string()});
    for suite in selection::SUITES {
        outputs[suite] = json!(full.to_string());
    }
    outputs["ui"] = json!(selected.to_string());
    let mut needs = json!({"select": {"result": "success", "outputs": outputs}});
    for job in gate::ALWAYS
        .into_iter()
        .chain(selection::SUITES)
        .chain(["rust-test"])
    {
        needs[job] = json!({"result": "success"});
    }
    match result {
        Some(result) => needs["ui"]["result"] = json!(result),
        None => {
            needs.as_object_mut().unwrap().remove("ui");
        }
    }
    needs
}

#[test]
fn ci_select_gate_requires_the_ui_job_exactly_when_it_is_selected() {
    for full in [false, true] {
        for result in [Some("failure"), Some("cancelled"), Some("skipped"), None] {
            let red = format!("ui: {}", result.unwrap_or("missing"));
            assert_eq!(
                gate::problems(&needs(full, true, result), full),
                [red],
                "{full} {result:?}"
            );
            // A merge run is full and may still not reach the interface.
            assert!(
                gate::problems(&needs(full, false, result), full).is_empty(),
                "{full} {result:?}"
            );
        }
        for selected in [false, true] {
            let green = needs(full, selected, Some("success"));
            assert!(gate::problems(&green, full).is_empty(), "{full} {selected}");
        }
    }
}

#[test]
fn ci_select_gate_requires_the_ui_job_when_the_selection_says_nothing_of_it() {
    let mut silent = needs(false, false, Some("skipped"));
    silent["select"]["outputs"]
        .as_object_mut()
        .unwrap()
        .remove("ui");
    assert_eq!(gate::problems(&silent, false), ["ui: skipped"]);
}
