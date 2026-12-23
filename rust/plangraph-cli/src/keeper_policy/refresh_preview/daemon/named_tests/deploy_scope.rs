//! Check the native train scan against the frozen deployment gate.
use super::{json, namespace, Value};
use crate::keeper_policy::deploy_snapshot::Request;
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_with;
use std::fs;

/// Hosts that all hold the manifest unit's role; the first stands for this computer.
fn roster_of(ids: &[&str]) -> String {
    let hosts: Vec<Value> = ids
        .iter()
        .map(|id| {
            json!({
                "id":id, "aliases":[], "transport":"local", "os":"linux",
                "state_dir":"/fixture/state", "env":{"PG_HOST_ROLES":"keeper"},
                "caps":{"max_runs":1,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1},
                "warmup":{"warmup_s":1,"ramp_mb":{}}, "session_mb":1, "roles":["orchestrate"],
                "repos":{}
            })
        })
        .collect();
    json!({"version":1,"self":ids[0],"hosts":hosts}).to_string()
}

/// Attach hosts to a side service and keep both scopes for a binary added and edited in one train.
#[test]
fn manifest_train_scope_clears_the_real_deploy_gate() {
    let Some(py) = interpreter_with(
        module_path!(),
        "manifest_train_scope_clears_the_real_deploy_gate",
        |child| {
            let policy = crate::test_python::cargo_binary("plangraph")
                .expect("build the checkout's plangraph binary for the deploy gate");
            child.env("PG_KEEPER_POLICY_BIN", std::path::absolute(policy).unwrap());
            let roster = tempfile::tempdir().unwrap();
            let file = roster.path().join("hosts.json");
            fs::write(&file, roster_of(&["own", "fixture-node", "fixture-next"])).unwrap();
            child.env("PG_LANDING_HOSTS", file);
            roster
        },
    ) else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let repo = root.path();
    let git = |args: &[&str]| {
        let result = pg_worker_core::git_test_support::command(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    fs::create_dir_all(repo.join("deploy/systemd")).unwrap();
    fs::write(
        repo.join("deploy/manifest.toml"),
        r#"
[[unit]]
name = "fixture"
files = ["fixture.timer", "fixture.service", "fixture-health.service"]
hosts = ["keeper"]
first_run = "start fixture"
"#,
    )
    .unwrap();
    git(&["add", "deploy/manifest.toml"]);
    git(&["commit", "-qm", "fixture manifest"]);
    let base = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-qb", "topic"]);
    fs::write(
        repo.join("deploy/systemd/fixture-health.service"),
        "fixture",
    )
    .unwrap();
    let entry_point = repo.join("rust/fixture/src/main.rs");
    fs::create_dir_all(entry_point.parent().unwrap()).unwrap();
    fs::write(&entry_point, "fn main() {}\n").unwrap();
    git(&["add", "deploy/systemd", "rust"]);
    git(&[
        "commit",
        "-qm",
        "side service",
        "-m",
        "Plan-Item: demo:CHANGE",
    ]);
    let part = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-qb", "train", &base]);
    git(&[
        "merge",
        "--no-ff",
        "-qm",
        "part\n\nDeploy: fixture-node",
        "topic",
    ]);
    let first_merge = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-qb", "follow-up"]);
    fs::write(&entry_point, "fn main() { println!(\"fixture\"); }\n").unwrap();
    git(&[
        "commit",
        "-qam",
        "edit entry point",
        "-m",
        "Plan-Item: demo:CHANGE",
    ]);
    let follow_up = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "train"]);
    git(&[
        "merge",
        "--no-ff",
        "-qm",
        "follow-up\n\nDeploy: fixture-next",
        "follow-up",
    ]);
    let train = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "main"]);
    git(&["merge", "--no-ff", "-qm", "Landing train 1 (#2)", "train"]);
    let head = git(&["rev-parse", "HEAD"]);
    let request: Request = serde_json::from_value(json!({
        "repo":repo,"head":head,
        "history":{
            &base:[[],{"subject":"fixture manifest"}],
            &part:[[base],{"subject":"side service","merge":{"sha":head}}],
            &first_merge:[[base,part],{"subject":"part"}],
            &follow_up:[[first_merge],{"subject":"edit entry point","merge":{"sha":head}}],
            &train:[[first_merge,follow_up],{"subject":"follow-up"}],
            &head:[[base,train],{"subject":"Landing train 1 (#2)"}]
        },
        "trailed":{&part:["demo:CHANGE"],&follow_up:["demo:CHANGE"]},
        "items":{"demo:CHANGE":false}
    }))
    .unwrap();
    let report = request.read().unwrap();
    assert_eq!(report["git_processes"], 0);
    let proof = &report["proofs"]["demo:CHANGE"];
    let store = namespace(&py);
    store
        .set(
            "_frozen_release_coverage",
            &py.select_page(&py.dict().unwrap()).unwrap(),
        )
        .unwrap();
    // The gate asks the repository for the manifest and programs at the pinned head.
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let path = py.text(repo.to_str().unwrap()).unwrap();
    let repo_path = mock.call(&[], &[("return_value", &path)]).unwrap();
    let adapter = namespace(&py);
    adapter.set("repo_path", &repo_path).unwrap();
    let project = py.text("demo").unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    for (name, value) in [
        ("_adapter", &adapter),
        ("_merge_project", &project),
        ("_landing_floor", &none),
    ] {
        let method = mock.call(&[], &[("return_value", value)]).unwrap();
        store.set(name, &method).unwrap();
    }
    let gate = py
        .module("plangraph.keeper.store_close")
        .unwrap()
        .attr("CloseMixin")
        .unwrap()
        .attr("_deploy_pending")
        .unwrap();
    let pending = |evidence: Value| {
        store
            .set(
                "_evidence",
                &py.select_page(&py.json(&evidence).unwrap()).unwrap(),
            )
            .unwrap();
        gate.call(
            &[
                &store,
                &py.json(&json!({"key":"demo:CHANGE","project":"demo","epoch":1}))
                    .unwrap(),
                &py.json(&proof[1]).unwrap(),
                &py.json(&proof[0]).unwrap(),
            ],
            &[],
        )
        .unwrap()
        .decode_json::<Value>()
        .unwrap()
    };
    assert_eq!(
        pending(json!([])),
        json!([
            "fixture-next:bin:fixture",
            "fixture-node:bin:fixture",
            "fixture-node:fixture-health.service"
        ])
    );
    let evidence = |host, unit| {
        json!({"kind":"deploy","verified":true,"epoch":1,
            "ref":{"host":host,"unit":unit,"is_active":"active"}})
    };
    assert_eq!(
        pending(json!([
            evidence("fixture-node", "fixture-health.service"),
            evidence("fixture-node", "bin:fixture")
        ])),
        json!(["fixture-next:bin:fixture"])
    );
    assert_eq!(
        pending(json!([
            evidence("fixture-node", "fixture-health.service"),
            evidence("fixture-node", "bin:fixture"),
            evidence("fixture-next", "bin:fixture")
        ])),
        json!([])
    );
}
