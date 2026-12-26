use super::{jobs, needs, step_named, steps, workflow};
use regex::Regex;
use serde_json::{json, Value};
use std::{collections::BTreeMap, process::Command};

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
    assert_eq!(ui["needs"], json!(["select", "web-tools"]));
    assert_eq!(wf["jobs"]["web-tools"]["needs"], "select");
    assert!(step_named(ui, "Download prebuilt web checks").is_some());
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

/// The save check uses the prebuilt test in the jailed first shard and fails that shard on error.
#[test]
fn the_browser_and_keeper_save_test_is_required_in_the_first_shard() {
    let wf = workflow();
    let ui = &jobs(&wf)["ui"];
    let proof = step_named(ui, "Save an answer through the browser and Keeper").unwrap();
    assert_eq!(proof["if"], "matrix.shard == 1");
    assert_eq!(proof["uses"], "./.github/actions/bounded-step");
    assert_eq!(
        proof["with"]["command"],
        r#""$PLANGRAPH_UI_CHECK" ci ui-check kept"#
    );
    assert!(proof["continue-on-error"].is_null());
    assert!(ui["continue-on-error"].is_null());
    let probe = step_named(
        ui,
        "Check the opened project at desktop, tablet and phone sizes",
    )
    .unwrap();
    let command = probe["with"]["command"].as_str().unwrap();
    assert!(command.contains("ci ui-check fit"));
    assert!(
        !command.contains("--next-dir"),
        "the React build belongs in the jail"
    );
    let tools = &jobs(&wf)["web-tools"];
    let stage = step_named(tools, "Stage the browser checker and save test").unwrap();
    let command = stage["run"].as_str().unwrap();
    assert!(command.contains("--features web-save-proof --test owner_web --no-run"));
    assert!(command.contains("-p pg-page-check --bin pg-page-check"));
    assert!(command.contains("--lib --no-run --message-format=json"));
    let negative = step_named(
        ui,
        "Verify that the viewport probe rejects an off-screen project",
    )
    .unwrap();
    assert_eq!(negative["if"], "matrix.shard == 1");
    let command = negative["with"]["command"].as_str().unwrap();
    assert!(command.contains(
        "--exact next::tests::react_probe_fails_if_an_opened_project_is_outside --ignored"
    ));
    assert!(command.contains("1 passed; 0 failed; 0 ignored"));
    assert!(needs(&wf, "ci-gate").iter().any(|id| id == "ui"));
    assert!(needs(&wf, "ci-gate").iter().any(|id| id == "web-tools"));
}

/// The steps that run the interface's packages and tests, in their order, and their commands.
const RUNS: [(&str, &str); 2] = [
    (
        "Install the interface's packages",
        r#""$PLANGRAPH_UI_CHECK" ci ui-check install"#,
    ),
    (
        "Interface tests",
        r#""$PLANGRAPH_UI_CHECK" ci ui-check test --shard ${{ matrix.shard }}/2"#,
    ),
];

/// What a workflow lacks for the interface's tests to run in every shard and to count.
fn gaps(wf: &Value) -> Vec<String> {
    let ui = &wf["jobs"]["ui"];
    let mut gaps = Vec::new();
    if ui["strategy"]["matrix"] != json!({"shard": [1, 2]}) {
        gaps.push("the shards are not 1 and 2".to_owned());
    }
    if !ui["continue-on-error"].is_null() {
        gaps.push("the job may fail".to_owned());
    }
    let mut after = 0;
    for (name, command) in RUNS {
        let steps = steps(ui);
        let Some(at) = steps.iter().position(|step| step["name"] == name) else {
            gaps.push(format!("no step {name}"));
            continue;
        };
        let step = steps[at];
        if step["uses"] != "./.github/actions/bounded-step" || step["with"]["command"] != command {
            gaps.push(format!("{name}: another command"));
        }
        if !step["if"].is_null() || !step["continue-on-error"].is_null() {
            gaps.push(format!("{name}: may be skipped or may fail"));
        }
        if at < after {
            gaps.push(format!("{name}: too early"));
        }
        after = at + 1;
    }
    if !needs(wf, "ci-gate").iter().any(|id| id == "ui") {
        gaps.push("ci-gate does not wait for ui".to_owned());
    }
    let gate = step_named(
        &wf["jobs"]["ci-gate"],
        "Gate (jobs added beside the suites)",
    );
    let required = gate.filter(|step| step["continue-on-error"].is_null());
    if !required
        .and_then(|step| step["run"].as_str())
        .is_some_and(|run| run.contains(r#"if [ "$UI" = true ]; then require ui; fi"#))
    {
        gaps.push("ci-gate does not require ui".to_owned());
    }
    gaps
}

/// Both shards install and test, neither step can be left out or fail unseen, and `ci-gate`
/// requires the job. Each way of losing that is tried on a copy of the workflow.
#[test]
fn the_ui_job_installs_and_tests_in_both_shards_and_ci_gate_requires_it() {
    let wf = workflow();
    assert_eq!(gaps(&wf), Vec::<String>::new());
    let step = |wf: &mut Value, name: &str| -> usize {
        steps(&wf["jobs"]["ui"])
            .iter()
            .position(|step| step["name"] == name)
            .unwrap()
    };
    let mut broken: Vec<(String, Value)> = Vec::new();
    for (name, _) in RUNS {
        let mut copy = wf.clone();
        let at = step(&mut copy, name);
        copy["jobs"]["ui"]["steps"]
            .as_array_mut()
            .unwrap()
            .remove(at);
        broken.push((format!("{name} deleted"), copy));
        for (key, value) in [
            ("if", json!("false")),
            ("continue-on-error", json!(true)),
            ("with", json!({"seconds": 1, "command": "true"})),
        ] {
            let mut copy = wf.clone();
            let at = step(&mut copy, name);
            copy["jobs"]["ui"]["steps"][at][key] = value;
            broken.push((format!("{name} with {key}"), copy));
        }
    }
    for shards in [json!([1]), json!([1, 2, 3])] {
        let mut copy = wf.clone();
        copy["jobs"]["ui"]["strategy"]["matrix"]["shard"] = shards.clone();
        broken.push((format!("shards {shards}"), copy));
    }
    let mut copy = wf.clone();
    copy["jobs"]["ui"]["continue-on-error"] = json!(true);
    broken.push(("a job that may fail".into(), copy));
    let mut copy = wf.clone();
    let waited = copy["jobs"]["ci-gate"]["needs"].as_array_mut().unwrap();
    waited.retain(|id| id != "ui");
    broken.push(("ci-gate without the need".into(), copy));
    let mut copy = wf.clone();
    let steps = copy["jobs"]["ci-gate"]["steps"].as_array_mut().unwrap();
    steps.retain(|step| step["name"] != "Gate (jobs added beside the suites)");
    broken.push(("ci-gate without the requirement".into(), copy));
    for (what, copy) in broken {
        assert!(!gaps(&copy).is_empty(), "{what} passes");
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

/// The computed GO reads the job matrix, so each tier with the browser job names both shards.
#[test]
fn the_job_matrix_names_both_shards_of_the_ui_job() {
    let wf = workflow();
    let name = wf["jobs"]["ui"]["name"].as_str().unwrap();
    let matrix: BTreeMap<String, BTreeMap<String, String>> =
        toml::from_str(include_str!("../../../../deploy/ci-watch/matrix.toml")).unwrap();
    let browser = "UI tests in headless Chromium";
    let tiers: Vec<_> = matrix
        .iter()
        .filter(|(_, jobs)| jobs.contains_key(browser))
        .collect();
    assert_eq!(tiers.len(), 2, "the tiers with {browser}");
    for (tier, jobs) in tiers {
        for shard in ["1", "2"] {
            let job = name.replace("${{ matrix.shard }}", shard);
            let suite = jobs.get(&job).map(String::as_str);
            assert_eq!(suite, Some("ui"), "{tier}: {job}");
        }
    }
}
