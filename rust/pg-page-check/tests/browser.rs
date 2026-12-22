#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{Value, json};
use std::{env, fs, path::PathBuf};

/// Build five projects, with 48 phases arranged in 14 dependency layers.
fn snapshot() -> Value {
    let mut items = Vec::new();
    for phase in 0..48 {
        let layer = phase * 14 / 48;
        for index in 0..22 {
            let mut deps = Vec::new();
            if index == 0 && layer > 0 {
                deps.extend(
                    (0..phase)
                        .filter(|p| p * 14 / 48 + 1 == layer)
                        .map(|p| format!("plangraph:P{p}-0")),
                );
                if layer > 1 {
                    deps.push(format!(
                        "plangraph:P{}-0",
                        (0..phase).find(|p| p * 14 / 48 + 2 == layer).unwrap()
                    ));
                }
            }
            items.push(json!({
                "key": format!("plangraph:P{phase}-{index}"), "title": format!("Task {phase}-{index}"),
                "project": "plangraph", "phase": format!("Phase {phase:02}"), "state": "open", "deps": deps
            }));
        }
    }
    for (project, phases) in [
        ("basic-analysis", 4),
        ("field-notes", 2),
        ("one-phase", 1),
        ("Sample-lab", 3),
    ] {
        for phase in 0..phases {
            items.push(json!({
                "key": format!("{project}:T{phase}"), "title": "Sample task",
                "project": project, "phase": format!("Phase {phase}"), "state": "open",
                "deps": ["plangraph:P0-0"]
            }));
        }
    }
    json!({"items": items})
}

/// Exercise the public renderer and browser at desktop and phone sizes.
#[test]
#[ignore = "requires Chromium headless shell and the Python renderer"]
fn rendered_graph_fits_open_projects() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let snapshot_path = scratch.path().join("snapshot.json");
    let page = scratch.path().join("plan.html");
    fs::write(&snapshot_path, snapshot().to_string()).unwrap();
    let mut renderer = test_python::command();
    if let Some(root) = env::var_os("PLANGRAPH_PAGE_CHECK_SOURCE").map(PathBuf::from) {
        renderer
            .current_dir(&root)
            .env("PYTHONPATH", root.join("src"));
    }
    let result = renderer
        .args(["-m", "plangraph.render", "--snapshot"])
        .arg(snapshot_path)
        .arg("--out")
        .arg(&page)
        .arg("--cdn")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "renderer failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let browser = pg_page_check::browser(None).unwrap();
    let mut faults = Vec::new();
    for (w, h) in [(1600, 1000), (390, 844)] {
        faults.extend(
            pg_page_check::check(&page, &browser, w, h)
                .unwrap()
                .into_iter()
                .map(|fault| format!("{w}x{h}: {fault}")),
        );
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// The store alone parses and writes the sharing address.
#[test]
fn address_codec_owned_by_store() {
    let boot = include_str!("../../../src/plangraph/web/page_boot.js");
    let store = include_str!("../../../src/plangraph/web/page_store.js");
    assert!(boot.lines().count() <= 400);
    assert!(store.contains("function hashDecode"));
    assert!(store.contains("function hashEncode"));
    assert!(boot.contains("PlanUI.PageURL.read"));
    for implementation in [
        "function hashDecode",
        "function hashEncode",
        "location.search",
        "history.replaceState",
    ] {
        assert!(
            !boot.contains(implementation),
            "{implementation} belongs in the store"
        );
    }
}
