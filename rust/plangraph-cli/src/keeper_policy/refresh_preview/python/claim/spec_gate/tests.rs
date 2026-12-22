//! Drive the gate's Store wrappers and its migration step on a disposable Keeper database.
use super::super::super::super::daemon::test_support::interpreter_with;
use super::super::super::{Object, Python};
use super::super::tests::{git, keeper_postgres};
use super::DbLedger;
use crate::keeper_policy::project_spec_gate::{migrate, store::Ledger};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

/// Land a complete packet for `demo:READY` on main.
fn packet(repo: &Path) {
    git(repo, &["init", "-qb", "main"]);
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(repo.join("docs/specs")).unwrap();
    fs::write(repo.join("src/ready.rs"), "ready").unwrap();
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-qm", "code"]);
    let base = git(repo, &["rev-parse", "HEAD"]);
    let card = json!({"project":"demo","cards":{"READY":{"write_set":["src/ready.rs"]}}});
    let card = card.to_string();
    let rows = "path\tdisposition\trequired\trow IDs\tlabel\n";
    let digest = |text: &str| format!("{:x}", Sha256::digest(text.as_bytes()));
    let spec = format!(
        "# READY\n\n- base commit. {base}\n- card SHA-256. {}\n- tree SHA-256. {}\n",
        digest(&card),
        digest(rows)
    );
    fs::write(repo.join("docs/specs/READY.card.yaml"), card).unwrap();
    fs::write(repo.join("docs/specs/READY.tree.tsv"), rows).unwrap();
    fs::write(repo.join("docs/specs/READY.md"), spec).unwrap();
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-qm", "spec"]);
}

/// A seeded fixture Store whose Git adapter reads `repo`.
fn world<'py>(py: &'py Python, repo: &Path) -> Object<'py> {
    let path = py
        .module("pathlib")
        .unwrap()
        .method("Path", &[&py.text(repo.to_str().unwrap()).unwrap()])
        .unwrap();
    let util = py.module("keeper_util").unwrap();
    let world = util.method("World", &[&path]).unwrap();
    let lanes = json!([["READY", []], ["NONE", []], ["LIVE", []]]);
    util.method("seed", &[&world, &py.json(&lanes).unwrap()])
        .unwrap();
    let sources = py
        .json(&json!({"demo":{"path":repo,"ref":"main"}}))
        .unwrap();
    let adapter = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .method("GitAdapter", &[&sources])
        .unwrap();
    let context = py
        .module("builtins")
        .unwrap()
        .attr("dict")
        .unwrap()
        .call(&[], &[("git", &adapter)])
        .unwrap();
    world.attr("store").unwrap().set("ctx", &context).unwrap();
    world
}

#[test]
fn store_claims_show_ready_and_counts_apply_the_installed_gate() {
    const DB: &str = "PG_NATIVE_SPEC_GATE_DB";
    let Some(py) = interpreter_with(
        module_path!(),
        "store_claims_show_ready_and_counts_apply_the_installed_gate",
        |child| {
            child.env_remove(DB);
            let postgres = keeper_postgres::command();
            if let Some(postgres) = &postgres {
                child.env(DB, "1");
                for (key, value) in postgres.get_envs() {
                    match value {
                        Some(value) => child.env(key, value),
                        None => child.env_remove(key),
                    };
                }
            }
            postgres
        },
    ) else {
        return;
    };
    if std::env::var_os(DB).is_none() {
        return;
    }
    let repo = tempfile::tempdir().unwrap();
    packet(repo.path());
    let private = tempfile::tempdir().unwrap();
    let config = private.path().join("keeper.json");
    fs::write(&config, r#"{"spec_gate":{"demo":"enforce"}}"#).unwrap();

    let world = world(&py, repo.path());
    let store = world.attr("store").unwrap();
    let principal = |name: &str| world.method("p", &[&py.text(name).unwrap()]).unwrap();
    let (claimant, router) = (principal("l1main"), principal("router"));
    let text = |value: &str| py.text(value).unwrap();
    // Claimed before activation.
    store
        .method("claim", &[&claimant, &text("demo:LIVE")])
        .unwrap();
    py.bind_claim_landings().unwrap();
    py.bind_spec_gate(&config).unwrap();

    let missing = py.spec_gate_ready(&store).unwrap_err();
    assert!(missing.contains("keeper-restart"), "{missing}");
    let dsn = private.path().join("dsn");
    fs::write(&dsn, std::env::var("PG_DSN").unwrap()).unwrap();
    let schema: String = store
        .attr("conn")
        .unwrap()
        .attr("schema")
        .unwrap()
        .decode_json()
        .unwrap();
    migrate::apply(&dsn, Some(&schema)).unwrap();
    migrate::apply(&dsn, Some(&schema)).unwrap();
    py.spec_gate_ready(&store).unwrap();

    assert!(store
        .method("claim", &[&claimant, &text("demo:NONE")])
        .is_err());
    let due = DbLedger::new(&py, &store)
        .unwrap()
        .get("due", "demo:NONE")
        .unwrap()
        .unwrap();
    assert_eq!(due["code"], "needs_spec");
    let claim: Value = store
        .method("claim", &[&claimant, &text("demo:READY")])
        .unwrap()
        .decode_json()
        .unwrap();
    assert_eq!(claim["epoch"], 1);

    let show = |key: &str| -> Value {
        store
            .method("show", &[&router, &text(key)])
            .unwrap()
            .decode_json()
            .unwrap()
    };
    assert_eq!(show("demo:NONE")["spec_gate"]["code"], "needs_spec");
    assert_eq!(show("demo:READY")["spec_gate"]["admit"], true);
    assert_eq!(show("demo:LIVE")["spec_gate"]["detail"], "started");

    let route = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .attr("ROUTER_VERBS")
        .unwrap()
        .method("__getitem__", &[&text("spec_gate")])
        .unwrap();
    let ask = |principal: &Object<'_>, body: Value| -> Value {
        route
            .call(&[&store, principal, &py.json(&body).unwrap()], &[])
            .unwrap()
            .decode_json()
            .unwrap()
    };
    let checked = ask(&router, json!({"op":"check","keys":["demo:NONE"]}));
    assert_eq!(checked["items"][0]["code"], "needs_spec");
    let run = ask(&claimant, json!({"op":"reserve","keys":["demo:NONE"]}))["run"].clone();
    let lease = ask(
        &claimant,
        json!({"op":"lease","run":run,"keys":["demo:NONE"]}),
    );
    assert_eq!(lease["paths"][0], "docs/specs/NONE.md");
    ask(&claimant, json!({"op":"release","run":run}));
    let counts = ask(&router, json!({"op":"counts"}));
    let demo = &counts["projects"]["demo"];
    assert_eq!(demo["claimable_before"], 1, "{counts}");
    assert_eq!(demo["claimable_after"], 0, "{counts}");
    assert_eq!(demo["live_with_findings"], json!(["demo:LIVE: needs_spec"]));
}
