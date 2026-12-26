/// Verify that a detached generation can publish a batch of deployment observations.
fn exercise_batch_observations(py: &Python, scan: &Object<'_>) {
    let root = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(root.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    std::fs::write(root.path().join("delivery.md"), "delivery").unwrap();
    git(&["add", "delivery.md"]);
    git(&["commit", "-qm", "work\n\nPlan-Item: demo:A"]);
    let head = git(&["rev-parse", "HEAD"]);
    let git_cfg = py.json(&json!({"demo":root.path()})).unwrap();
    let git_adapter = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .method("GitAdapter", &[&git_cfg])
        .unwrap();
    let ci_cfg = py.json(&json!({"demo":"none"})).unwrap();
    let ci = py
        .module("plangraph.keeper.evidence_ci")
        .unwrap()
        .method("CIAdapter", &[&ci_cfg])
        .unwrap();
    scan.set("_adapter", &py.select_page(&ci).unwrap()).unwrap();
    for name in ["_landings", "_deploy_warm", "_named_landings", "_lanes"] {
        scan.set(name, &py.dict().unwrap()).unwrap();
    }
    scan.set(
        "_warm_landings",
        &py.module("unittest.mock")
            .unwrap()
            .method("Mock", &[])
            .unwrap(),
    )
    .unwrap();
    scan.set("_LANDING_MISS_S", &py.int(600).unwrap()).unwrap();
    scan.set("now", &py.select_page(&py.int(1).unwrap()).unwrap())
        .unwrap();
    scan.set(
        "_deploy_inputs",
        &py.json(&json!({"demo:A":{"note":"","description":"ordinary"}}))
            .unwrap(),
    )
    .unwrap();
    let item = json!({"sha":head,"subject":"work"});
    let index = py
        .json(&json!({"target":head,"merged_history":{&head:[[],&item]},
        "trailed":{&head:["demo:A"]},"commits":{"demo:A":[&item]},"order":{&head:0},"branches":[],"prs":{}}))
        .unwrap();
    let candidates = py.json(&json!([["demo:A", "demo"]])).unwrap();
    let project = py.text("demo").unwrap();
    let clock = py.module("time").unwrap().attr("monotonic").unwrap();
    let timing = py
        .module("plangraph.keeper.timing")
        .unwrap()
        .method(
            "MergeRefreshTiming",
            &[&clock.call(&[], &[]).unwrap(), &clock],
        )
        .unwrap();
    let active = timing.method("active", &[]).unwrap();
    py.with(&active, |_| {
        super::super::observations::warm(
            py,
            scan,
            &git_adapter,
            &project,
            &index,
            &candidates,
            &py.dict()?,
        )
    })
    .unwrap();
    let prior = scan.attr("_deploy_warm").unwrap();
    let key = py
        .arguments(&[&project, &py.text("demo:A").unwrap()])
        .unwrap();
    let result: serde_json::Value = prior
        .method("__getitem__", &[&key])
        .unwrap()
        .decode_json()
        .unwrap();
    assert_eq!(result["changes"], json!([["A", "delivery.md"]]));
    let stage = timing
        .attr("elapsed")
        .unwrap()
        .decode_json::<serde_json::Value>()
        .unwrap();
    assert!(stage["merged_pr_for"].as_f64().unwrap() > 0.0);
}
