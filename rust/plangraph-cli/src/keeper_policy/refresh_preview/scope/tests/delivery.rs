//! Exercise spec and code landings through Keeper's frozen automatic close pass.
use super::{json, Object, Python};
use serde_json::Value;
use std::{fs, path::Path};

/// Run fixture Git with an isolated identity and config.
fn git(repo: &Path, args: &[&str]) {
    let output = pg_worker_core::git_test_support::command(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
}

/// A mixed PR can carry a code commit without an item trailer and still deliver the item.
fn landings(repo: &Path) {
    let git = |args: &[&str]| git(repo, args);
    git(&["init", "-qb", "main"]);
    git(&["commit", "--allow-empty", "-qm", "base"]);
    for (number, name, paths, trailers) in [
        (
            1,
            "spec",
            &[
                "docs/specs/design.md",
                "changelog.d/design.md",
                "docs-map.d/design.map",
            ][..],
            "Plan-Item: demo:SPEC\nPlan-Item: demo:REOPENED\nPlan-Item: demo:CODE",
        ),
        (
            2,
            "mixed",
            &["docs/specs/mixed.md"][..],
            "Plan-Item: demo:MIXED",
        ),
        (3, "code", &["src/delivery.rs"][..], "Plan-Item: demo:CODE"),
    ] {
        git(&["checkout", "-qb", name]);
        for path in paths {
            let path = repo.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "delivery\n").unwrap();
        }
        git(&["add", "."]);
        git(&["commit", "-qm", &format!("deliver {name}\n\n{trailers}")]);
        if name == "mixed" {
            fs::create_dir_all(repo.join("src")).unwrap();
            fs::write(repo.join("src/mixed.rs"), "// mixed delivery\n").unwrap();
            git(&["add", "src/mixed.rs"]);
            git(&["commit", "-qm", "implement the spec"]);
        }
        git(&["checkout", "-q", "main"]);
        git(&[
            "merge",
            "--no-ff",
            "-qm",
            &format!("Merge pull request #{number} from fixture/{name}"),
            name,
        ]);
        git(&["branch", "-D", name]);
    }
}

/// Land thirteen independent keys in one PR and a refresh-only delivery in another.
fn batch_landings(repo: &Path) -> (Vec<String>, Vec<String>) {
    let git = |args: &[&str]| git(repo, args);
    let spec_keys: Vec<_> = (1..=6).map(|i| format!("SPEC-{i}")).collect();
    let code_keys: Vec<_> = (1..=7).map(|i| format!("CODE-{i}")).collect();
    git(&["checkout", "-qb", "batch"]);
    for (directory, keys) in [("docs/specs", &spec_keys), ("src", &code_keys)] {
        for key in keys {
            let path = format!("{directory}/{key}.rs");
            fs::write(repo.join(&path), "delivery\n").unwrap();
            git(&["add", &path]);
            git(&[
                "commit",
                "-qm",
                &format!("deliver {key}\n\nPlan-Item: demo:{key}"),
            ]);
        }
    }
    git(&["checkout", "-q", "main"]);
    git(&[
        "merge",
        "--no-ff",
        "-qm",
        "Merge pull request #4 from fixture/batch",
        "batch",
    ]);
    git(&["checkout", "-qb", "refresh"]);
    fs::write(repo.join("docs/specs/refresh.md"), "specification\n").unwrap();
    git(&["add", "docs/specs/refresh.md"]);
    git(&[
        "commit",
        "-qm",
        "specify refresh\n\nPlan-Item: demo:REFRESH",
    ]);
    git(&["checkout", "-q", "main"]);
    fs::write(repo.join("src/upstream.rs"), "// upstream\n").unwrap();
    git(&["add", "src/upstream.rs"]);
    git(&["commit", "-qm", "upstream change"]);
    git(&["checkout", "-q", "refresh"]);
    git(&["merge", "--no-ff", "--no-commit", "main"]);
    fs::write(repo.join("src/upstream.rs"), "// merge resolution\n").unwrap();
    git(&["add", "src/upstream.rs"]);
    git(&[
        "commit",
        "-qm",
        "Merge main into refresh\n\nPlan-Item: demo:REFRESH",
    ]);
    git(&["checkout", "-q", "main"]);
    git(&[
        "merge",
        "--no-ff",
        "-qm",
        "Merge pull request #5 from fixture/refresh",
        "refresh",
    ]);
    (spec_keys, code_keys)
}

/// Put the item trailer on the plain merge itself, with code on its second parent.
fn plain_landing(repo: &Path) {
    git(repo, &["checkout", "-qb", "plain"]);
    fs::write(repo.join("src/plain.rs"), "// plain delivery\n").unwrap();
    git(repo, &["add", "src/plain.rs"]);
    git(repo, &["commit", "-qm", "implement plain delivery"]);
    git(repo, &["checkout", "-q", "main"]);
    git(
        repo,
        &[
            "merge",
            "--no-ff",
            "-qm",
            "Merge branch 'plain'\n\nPlan-Item: PLAIN",
            "plain",
        ],
    );
}

/// Refuse a spec PR on the initial pass and on a later pass after an item reopens.
pub(super) fn exercise_spec_only_landings<'py>(py: &'py Python) {
    let repo = tempfile::tempdir().unwrap();
    landings(repo.path());
    let (mut spec_keys, code_keys) = batch_landings(repo.path());
    plain_landing(repo.path());
    let repos = json!({"demo": repo.path(), "peer": repo.path(), "plangraph": repo.path()});
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let stub = |value: &Object<'py>| mock.call(&[], &[("return_value", value)]).unwrap();
    let builtins = py.module("builtins").unwrap();
    let none = builtins.attr("None").unwrap();
    let no = builtins.attr("False").unwrap();
    let git = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .method("GitAdapter", &[&py.json(&repos).unwrap()])
        .unwrap();
    let ctx = py.dict().unwrap();
    ctx.method("__setitem__", &[&py.text("git").unwrap(), &git])
        .unwrap();
    let store = py
        .module("plangraph.keeper.store")
        .unwrap()
        .attr("Store")
        .unwrap()
        .call(&[&mock.call(&[], &[]).unwrap()], &[("ctx", &ctx)])
        .unwrap();
    let item = |name: &str, state, epoch| {
        json!({
            "key":format!("demo:{name}"), "project":"demo", "state":state, "epoch":epoch,
            "kind":"lane", "review_tier":"none"
        })
    };
    let spec = item("SPEC", "open", 1);
    let mut items = vec![
        item("CODE", "open", 1),
        item("MIXED", "open", 1),
        item("REOPENED", "done", 1),
        spec,
    ];
    let candidates = mock.call(&[], &[]).unwrap();
    let fresh = mock.call(&[], &[]).unwrap();
    store.set("_auto_merge_candidates", &candidates).unwrap();
    store.set("_get_or_refuse", &fresh).unwrap();
    let closed = stub(&py.json(&json!({"state":"done"})).unwrap());
    for (name, value) in [
        ("_check_principal", stub(&none)),
        ("_assert_unlocked", stub(&none)),
        ("_audit", stub(&none)),
        ("_card_requires_non_anthropic_seats", stub(&no)),
        ("_close_pending_reasons", builtins.attr("dict").unwrap()),
        ("_warm_landings", stub(&none)),
        ("_live_status", stub(&none)),
        ("_landing_floor", stub(&none)),
        ("_deploy_pending", stub(&py.json(&json!([])).unwrap())),
        (
            "_landing_evidence",
            stub(&py.json(&json!({"flags":{}})).unwrap()),
        ),
        ("_land_merged", closed.owned()),
    ] {
        store.set(name, &value).unwrap();
    }
    let server = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[("store", &store)])
        .unwrap();
    let config = py
        .module("plangraph.keeper.config")
        .unwrap()
        .method(
            "Config",
            &[
                &py.json(&json!({"repos":{
                    "demo": {"path":repo.path(), "allow_plain_merge_landing":true},
                    "peer": {"path":repo.path()},
                    "plangraph": {"path":repo.path(), "allow_plain_merge_landing":true}
                }}))
                .unwrap(),
                &py.text(repo.path().to_str().unwrap()).unwrap(),
            ],
        )
        .unwrap();
    server.set("config", &config).unwrap();
    let refresh = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .method("MergeRefresh", &[&server])
        .unwrap();
    server.set("merge_refresh", &refresh).unwrap();
    py.daemon_ready(&py.dict().unwrap())
        .unwrap()
        .call(&[&server], &[])
        .unwrap();
    let class = py
        .module("plangraph.keeper.api")
        .unwrap()
        .attr("KeeperHandler")
        .unwrap();
    let handler = builtins
        .attr("object")
        .unwrap()
        .method("__new__", &[&class])
        .unwrap();
    handler.set("server", &server).unwrap();
    let principal = py
        .module("plangraph.keeper.auth")
        .unwrap()
        .method(
            "Principal",
            &[
                &py.text("system").unwrap(),
                &py.text("system").unwrap(),
                &py.json(&json!([])).unwrap(),
                &none,
            ],
        )
        .unwrap();
    let pass = |items: &[Value], apply| -> Value {
        let project = py.text(items[0]["project"].as_str().unwrap()).unwrap();
        let live = items
            .iter()
            .filter(|item| item["state"] == "open")
            .collect::<Vec<_>>();
        candidates
            .set("return_value", &py.json(&live).unwrap())
            .unwrap();
        let rows = items
            .iter()
            .map(|item| (item["key"].as_str().unwrap(), item))
            .collect::<std::collections::BTreeMap<_, _>>();
        fresh
            .set(
                "side_effect",
                &py.json(&rows).unwrap().attr("__getitem__").unwrap(),
            )
            .unwrap();
        store
            .set("_deploy_inputs", &py.json(&rows).unwrap())
            .unwrap();
        let active = live
            .iter()
            .map(|item| [&item["key"], &item["project"]])
            .collect::<Vec<_>>();
        let index = py
            .module("plangraph.keeper.context_sources")
            .unwrap()
            .method("work_index", &[&git, &project])
            .unwrap();
        let warmed = py.dict().unwrap();
        warmed.method("__setitem__", &[&project, &index]).unwrap();
        store.set("_warmed", &warmed).unwrap();
        for field in ["_deploy_warm", "_lanes"] {
            store.set(field, &py.dict().unwrap()).unwrap();
        }
        super::super::super::observations::warm(
            py,
            &store,
            &git,
            &project,
            &index,
            &py.json(&active).unwrap(),
            &py.dict().unwrap(),
        )
        .unwrap();
        refresh.set("state", &py.text("ready").unwrap()).unwrap();
        refresh
            .set("expires_at", &py.int(i64::MAX).unwrap())
            .unwrap();
        handler
            .method(
                "_write",
                &[
                    &py.text("close_merged_auto").unwrap(),
                    &py.json(&json!({"apply":apply})).unwrap(),
                    &principal,
                ],
            )
            .unwrap()
            .decode_json()
            .unwrap()
    };
    let listed = |key: &str| json!([{"key":key,"state":"open","reason":"evidence_unverified: spec_only_landing"}]);
    let preview = pass(&items, false);
    assert_eq!(preview["listed"], listed("demo:SPEC"), "{preview}");
    let report = pass(&items, true);
    assert_eq!(report["closed"][0]["key"], "demo:CODE", "{report}");
    let code_proofs = report["closed"][0]["prs"].as_array().unwrap();
    assert_eq!(code_proofs.len(), 1);
    assert_eq!(code_proofs[0]["pr"], 3);
    assert_eq!(report["closed"][1]["key"], "demo:MIXED", "{report}");
    assert_eq!(report["listed"], listed("demo:SPEC"));
    items = vec![item("REOPENED", "open", 2)];
    let reopened = pass(&items, true);
    assert_eq!(reopened["listed"], listed("demo:REOPENED"));
    assert_eq!(reopened["closed"], json!([]));
    assert_eq!(
        closed
            .attr("call_count")
            .unwrap()
            .decode_json::<u32>()
            .unwrap(),
        2
    );
    spec_keys.push("REFRESH".into());
    let batch = spec_keys
        .iter()
        .chain(&code_keys)
        .map(|key| item(key, "open", 1))
        .collect::<Vec<_>>();
    let report = pass(&batch, true);
    assert_eq!(
        report["closed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|close| close["key"].as_str().unwrap().to_owned())
            .collect::<std::collections::BTreeSet<_>>(),
        code_keys.iter().map(|key| format!("demo:{key}")).collect(),
        "{report}"
    );
    for key in &spec_keys {
        let expected = listed(&format!("demo:{key}"));
        assert!(
            report["listed"].as_array().unwrap().contains(&expected[0]),
            "{report}"
        );
    }
    for name in ["peer", "plangraph", "demo"] {
        let mut candidate = item("PLAIN", "open", 1);
        candidate["key"] = json!(format!("{name}:PLAIN"));
        candidate["project"] = json!(name);
        let report = pass(&[candidate], true);
        if name == "demo" {
            assert_eq!(report["closed"][0]["key"], "demo:PLAIN", "{report}");
            assert_eq!(
                report["closed"][0]["prs"][0]["plain_merge"], true,
                "{report}"
            );
        } else {
            assert_eq!(report["closed"], json!([]), "{report}");
            assert_eq!(
                report["listed"][0]["reason"], "evidence_unverified: merged_pr_missing",
                "{report}"
            );
        }
    }
}
