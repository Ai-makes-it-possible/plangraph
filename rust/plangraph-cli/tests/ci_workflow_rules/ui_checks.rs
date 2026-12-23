use super::{jobs, needs, step_named, steps, workflow};
use regex::Regex;
use serde_json::json;
use std::process::Command;

/// The steps of the job browser that the interface's job takes as they are.
const SHARED: [&str; 9] = [
    "Set up Python 3.12",
    "Install test deps",
    "Restore Playwright browser cache",
    "List Chromium system dependencies",
    "Restore apt package cache",
    "Install Chromium system dependencies",
    "Save apt package cache",
    "Install Chromium",
    "Save Playwright browser cache",
];

/// The interface's job is selected like every suite, takes the browser job's steps for the
/// packages, the cache and the download retry, and runs npm only through the jail command.
#[test]
fn the_ui_job_reuses_the_browser_steps_and_runs_npm_only_in_the_jail() {
    let wf = workflow();
    let ui = &jobs(&wf)["ui"];
    assert_eq!(ui["needs"], "select");
    assert_eq!(ui["if"], "needs.select.outputs.ui == 'true'");
    assert_eq!(
        wf["jobs"]["select"]["outputs"]["ui"],
        "${{ steps.sel.outputs.ui }}"
    );
    for name in SHARED {
        let own = step_named(ui, name).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(Some(own), step_named(&jobs(&wf)["browser"], name), "{name}");
    }
    assert_eq!(ui["env"]["PLAYWRIGHT_PIN"], "ui/package-lock.json");
    let cache = step_named(ui, "Restore Playwright browser cache").unwrap();
    let key = cache["with"]["key"].as_str().unwrap();
    assert!(key.contains("hashFiles(env.PLAYWRIGHT_PIN"), "{key}");
    let node = Regex::new(r#"(^|[\s;&|("'])(npm|npx|node)(\s|$)"#).unwrap();
    for step in steps(ui) {
        for text in [&step["run"], &step["with"]["command"]] {
            let text = text.as_str().unwrap_or_default();
            assert!(!node.is_match(text), "npm or node outside the jail: {text}");
        }
    }
}

/// The step for jobs beside the suites requires the job too: the base gate of the pull
/// request that brings the job in does not know it.
#[test]
fn the_gate_step_beside_the_suites_requires_a_selected_ui_job() {
    let wf = workflow();
    assert!(needs(&wf, "ci-gate").iter().any(|id| id == "ui"));
    let step = step_named(&jobs(&wf)["ci-gate"], "Gate (jobs added beside the suites)").unwrap();
    assert_eq!(step["env"]["UI"], "${{ needs.select.outputs.ui }}");
    for selected in [true, false] {
        for result in [
            Some("success"),
            Some("failure"),
            Some("cancelled"),
            Some("skipped"),
            None,
        ] {
            let needs =
                result.map_or_else(|| json!({}), |result| json!({"ui": {"result": result}}));
            let status = Command::new("bash")
                .args(["-c", step["run"].as_str().unwrap()])
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("NEEDS_JSON", needs.to_string())
                .env("EVENT", "merge_group")
                .env("SELECT_RESULT", "success")
                .env("UI", selected.to_string())
                .envs(
                    ["DUPLICATE", "FULL", "AFFECTED", "RUST", "RUST_WORKER"].map(|name| (name, "")),
                )
                .envs(["PYTEST", "PYTEST_PG", "WINDOWS_REQUIRED"].map(|name| (name, "")))
                .status()
                .unwrap();
            let green = !selected || result == Some("success");
            assert_eq!(status.success(), green, "{selected} {result:?}");
        }
    }
}
