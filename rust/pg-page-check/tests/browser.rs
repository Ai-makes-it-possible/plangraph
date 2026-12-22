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
        ("solo-project", 1),
        ("sample-project", 3),
    ] {
        for phase in 0..phases {
            items.push(json!({
                "key": format!("{project}:T{phase}"), "title": "Sample task",
                "project": project, "phase": format!("Phase {phase}"), "state": "open",
                "deps": ["plangraph:P0-0"]
            }));
        }
    }
    items.push(json!({
        "key": "field-notes:unphased", "title": "Unphased task",
        "project": "field-notes", "state": "open", "deps": ["field-notes:T0"]
    }));
    for task in 0..205 {
        items.push(json!({
            "key": format!("basic-analysis:B{task:03}"), "title": format!("Budget task {task}"),
            "project": "basic-analysis", "phase": "Budgeted", "state": "open", "deps": []
        }));
    }
    json!({"items": items, "questions": [{
        "id": "Q-1", "project": "field-notes", "item": "field-notes:T0",
        "status": "open", "text": "Review the fixture."
    }]})
}

/// Render the snapshot through the public renderer within the test's command limit.
fn render(scratch: &pg_page_check::Scratch, snapshot: Value) -> PathBuf {
    let snapshot_path = scratch.path().join("snapshot.json");
    let page = scratch.path().join("plan.html");
    fs::write(&snapshot_path, snapshot.to_string()).unwrap();
    let mut python = test_python::command();
    if let Some(root) = env::var_os("PLANGRAPH_PAGE_CHECK_SOURCE").map(PathBuf::from) {
        python
            .current_dir(&root)
            .env("PYTHONPATH", root.join("src"));
    }
    let mut renderer = std::process::Command::new("timeout");
    renderer
        .arg("60")
        .arg(python.get_program())
        .args(python.get_args());
    for (key, value) in python.get_envs() {
        if let Some(value) = value {
            renderer.env(key, value);
        } else {
            renderer.env_remove(key);
        }
    }
    if let Some(dir) = python.get_current_dir() {
        renderer.current_dir(dir);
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
    page
}

/// Exercise the public renderer and browser at desktop, tablet and phone sizes.
#[test]
#[ignore = "requires Chromium headless shell and the Python renderer"]
fn rendered_graph_fits_open_projects() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let page = render(&scratch, snapshot());
    let browser = pg_page_check::browser(None).unwrap();
    let mut faults = Vec::new();
    for (w, h) in [(1600, 1000), (1024, 768), (390, 844)] {
        faults.extend(
            pg_page_check::check_with_options(
                &page,
                &browser,
                w,
                h,
                &pg_page_check::Options {
                    no_sandbox: env::var_os("PLANGRAPH_BROWSER_NO_SANDBOX").is_some(),
                    timeout: None,
                },
            )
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

/// The probe can run without Chromium's privileged sandbox on the build host.
#[test]
fn command_accepts_no_sandbox_and_timeout() {
    let result = std::process::Command::new("timeout")
        .args([
            "5",
            env!("CARGO_BIN_EXE_pg-page-check"),
            "--no-sandbox",
            "--timeout-s",
            "1",
        ])
        .output()
        .unwrap();
    let error = String::from_utf8(result.stderr).unwrap();
    assert!(!result.status.success());
    assert!(error.contains("--page FILE"), "{error}");
}

/// Collapsed labels use the graph style's explicit width and line wrapping.
#[test]
fn collapsed_style_wraps_label_to_card_width() {
    let styles = include_str!("../../../src/plangraph/web/page_graph_ext.js");
    let collapsed = styles
        .lines()
        .find(|line| line.contains(r#"selector: "node.phase-collapsed, node.project-collapsed""#))
        .unwrap();
    assert!(collapsed.contains(r#""text-max-width": 10000"#));
    assert!(collapsed.contains(r#"wrapLabel(ele.data("label"), 272,"#));
}

/// Inject the kind of in-place mutations that aliased camera snapshots miss.
#[test]
#[ignore = "requires Chromium headless shell and the Python renderer"]
fn probe_detects_in_place_pan_and_position_changes() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let page = render(
        &scratch,
        json!({"items": [
            {"key": "sample:A", "project": "sample", "state": "open", "title": "A"}
        ]}),
    );
    let html = fs::read_to_string(&page).unwrap();
    let mutated = html.replace(
        "</body>",
        r#"
<script>
const originalDetails = PlanPage.renderDetails;
PlanPage.renderDetails = function (key) {
  originalDetails(key);
  const cy = PlanUI.GraphView.getCy();
  if (key && cy && PlanUI.Pages.current() === "graph") {
    cy.pan().x += 20;
    const node = cy.getElementById("t:" + key);
    if (node.length) node.position().x += 30;
  }
};
</script></body>"#,
    );
    assert_ne!(html, mutated);
    fs::write(&page, mutated).unwrap();
    let faults = pg_page_check::check_with_options(
        &page,
        &pg_page_check::browser(None).unwrap(),
        1600,
        1000,
        &pg_page_check::Options {
            no_sandbox: env::var_os("PLANGRAPH_BROWSER_NO_SANDBOX").is_some(),
            timeout: None,
        },
    )
    .unwrap();
    assert!(
        faults
            .iter()
            .any(|fault| fault == "opening details: camera pan changed"),
        "{faults:?}"
    );
    assert!(
        faults
            .iter()
            .any(|fault| fault == "opening details: graph nodes moved"),
        "{faults:?}"
    );
}
