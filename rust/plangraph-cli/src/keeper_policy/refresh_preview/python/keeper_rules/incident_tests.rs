//! A defect that returns after its item is done gets a linked item of its own.
use super::super::batch::{invoke, method};
use super::super::spec_prerequisites::kw_method;
use super::fixture::{lost_call, Fixture};
use super::{MethodDef, Raw};
use crate::keeper_policy::refresh_preview::daemon::{
    serve,
    test_support::{interpreter_for, interpreter_with},
};
use crate::runner::download::sha256_bytes;
use serde_json::{json, Value};
use std::path::Path;

const SRC: &str = "demo:SRC";
const CHILD: &str = "demo:SRC-REGRESSION-1";

/// A done lane under the goal that names a spec.
fn with_done_source(fixture: &Fixture<'_>) {
    fixture
        .call(
            "create_items",
            "router",
            &[
                json!([{"project":"demo","id":"SRC","under":"GOAL","title":"Ring the bell",
                "design_ref":"docs/specs/SRC.md","done_criteria":"The bell rings.",
                "description":"Why: silent.\nHow: ring it."}]),
            ],
        )
        .unwrap();
    finish(fixture, &[SRC]);
}

/// Finish items as the Keeper does, and freeze them as the PostgreSQL triggers do: the SQLite
/// fixture has none, so a write to a finished item would pass unnoticed.
fn finish(fixture: &Fixture<'_>, keys: &[&str]) {
    for key in keys {
        fixture.sql(&format!("UPDATE items SET state='done' WHERE key='{key}'"));
        fixture.sql(&format!(
            "INSERT INTO events(seq,ts,key,type,hash) SELECT COALESCE(MAX(seq),0)+1,\
             '2030-01-01T00:00:00Z','{key}','review_passed','' FROM events"
        ));
    }
    for (table, action, key) in [
        ("events", "INSERT", "NEW.key"),
        ("evidence", "INSERT", "NEW.key"),
        ("items", "UPDATE", "OLD.key"),
        ("edges", "INSERT", "NEW.src"),
    ] {
        fixture.sql(&format!(
            "CREATE TRIGGER IF NOT EXISTS locked_{table} BEFORE {action} ON {table} WHEN EXISTS \
             (SELECT 1 FROM events WHERE key={key} AND type='review_passed') \
             BEGIN SELECT RAISE(ABORT,'key is locked'); END"
        ));
    }
}

/// How many events an item has, the trace a rolled back write must not leave.
fn events(fixture: &Fixture<'_>, key: &str) -> String {
    fixture.text_of(&format!(
        "SELECT CAST(COUNT(*) AS TEXT) FROM events WHERE key='{key}'"
    ))
}

fn report(fixture: &Fixture<'_>, who: &str, text: &str) -> Result<Value, String> {
    fixture.call("incident", who, &[json!(SRC), json!(text)])
}

/// The incident texts of an item, in the order they arrived.
fn incidents(fixture: &Fixture<'_>, key: &str) -> Vec<Value> {
    fixture.show(key)["incidents"]
        .as_array()
        .map(|rows| rows.iter().map(|row| row["text"].clone()).collect())
        .unwrap_or_default()
}

#[test]
fn done_incident_creates_open_linked_regression() {
    let Some(py) = interpreter_for(
        module_path!(),
        "done_incident_creates_open_linked_regression",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_done_source(&fixture);
    let before = fixture.show(SRC);
    let reply = report(&fixture, "lead", "The bell is silent again.").unwrap();
    assert_eq!(reply["key"], CHILD);
    assert_eq!(reply["regression_of"], SRC);
    let child = fixture.show(CHILD);
    assert_eq!(child["state"], "open");
    assert_eq!(child["regression_of"], SRC);
    assert_eq!(child["corrects"], SRC);
    assert_eq!(child["design_ref"], "docs/specs/SRC.md");
    let description = child["description"].as_str().unwrap();
    assert!(
        description.contains("Why: The bell is silent again."),
        "{description}"
    );
    let parents = fixture.show("demo:GOAL")["depends_on"].to_string();
    assert!(parents.contains(CHILD), "{parents}");
    assert_eq!(incidents(&fixture, CHILD), ["The bell is silent again."]);
    let mut after = fixture.show(SRC);
    assert_eq!(after["state"], "done");
    assert_eq!(after["corrected_by"], json!([CHILD]));
    // The back-link is read from the child: nothing stored on the source changed.
    after["corrected_by"] = before["corrected_by"].clone();
    assert_eq!(after, before);
}

#[test]
fn second_incident_appends_to_open_regression() {
    let Some(py) = interpreter_for(module_path!(), "second_incident_appends_to_open_regression")
    else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_done_source(&fixture);
    report(&fixture, "lead", "First report.").unwrap();
    assert_eq!(
        report(&fixture, "router", "Second report.").unwrap()["key"],
        CHILD
    );
    fixture.sql("UPDATE items SET state='claimed' WHERE key='demo:SRC-REGRESSION-1'");
    assert_eq!(
        report(&fixture, "lead", "Third report.").unwrap()["key"],
        CHILD
    );
    assert_eq!(
        incidents(&fixture, CHILD),
        ["First report.", "Second report.", "Third report."]
    );
    assert!(fixture
        .call("show", "router", &[json!("demo:SRC-REGRESSION-2")])
        .is_err());
}

#[test]
fn closed_regression_allocates_new_suffix() {
    let Some(py) = interpreter_for(module_path!(), "closed_regression_allocates_new_suffix") else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_done_source(&fixture);
    report(&fixture, "lead", "First report.").unwrap();
    finish(&fixture, &[CHILD]);
    let second = report(&fixture, "lead", "Back once more.").unwrap();
    assert_eq!(second["key"], "demo:SRC-REGRESSION-2");
    assert_eq!(fixture.show(CHILD)["regression_of"], SRC);
    assert_eq!(incidents(&fixture, CHILD), ["First report."]);
}

#[test]
fn incident_preserves_existing_refusals() {
    let Some(py) = interpreter_for(module_path!(), "incident_preserves_existing_refusals") else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_done_source(&fixture);
    fixture.sql(
        "INSERT INTO principals(name,role,projects,active) VALUES('other','l1','[\"else\"]',1)",
    );
    let refused = |who: &str, args: &[Value], code: &str| {
        let message = fixture.call("incident", who, args).unwrap_err();
        assert!(message.starts_with(code), "{who}: {message}");
    };
    refused("other", &[json!(SRC), json!("Not mine.")], "forbidden");
    refused("lead", &[json!(SRC), json!(" ")], "validation");
    refused(
        "lead",
        &[json!(SRC), json!("Bad link."), json!("file:///tmp/x")],
        "validation",
    );
    assert!(fixture.call("show", "router", &[json!(CHILD)]).is_err());
    // A finished item is never cancelled, so the cancelled one is its own.
    fixture.sql("UPDATE items SET state='cancelled' WHERE key='demo:LAMPS'");
    refused(
        "lead",
        &[json!("demo:LAMPS"), json!("Too late.")],
        "bad_state",
    );
}

/// The goal of the source and a second goal that nothing connects with it.
fn with_two_goals(fixture: &Fixture<'_>) {
    fixture
        .call(
            "create_items",
            "router",
            &[
                json!([{"project":"demo","id":"EARLY","kind":"goal","title":"Sorts first",
                "priority":9,"depends_on":["SPARE"]},
                {"project":"demo","id":"SPARE","title":"Spare","done_criteria":"Spare.",
                "description":"Why: spare.\nHow: keep it."}]),
            ],
        )
        .unwrap();
    with_done_source(fixture);
}

#[test]
fn the_new_item_takes_the_goal_of_its_source_and_is_refused_when_every_goal_is_over() {
    let Some(py) = interpreter_for(
        module_path!(),
        "the_new_item_takes_the_goal_of_its_source_and_is_refused_when_every_goal_is_over",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_two_goals(&fixture);
    report(&fixture, "lead", "First report.").unwrap();
    let depends = |key: &str| fixture.show(key)["depends_on"].to_string();
    assert!(depends("demo:GOAL").contains(CHILD));
    assert!(!depends("demo:EARLY").contains(CHILD));
    // Every goal is finished and frozen: nothing can hold the next item, and nothing is written.
    finish(&fixture, &["demo:GOAL", "demo:EARLY", CHILD]);
    let message = report(&fixture, "lead", "Back again.").unwrap_err();
    assert!(message.contains("unreachable_goal"), "{message}");
    let second = "demo:SRC-REGRESSION-2";
    assert!(fixture.call("show", "router", &[json!(second)]).is_err());
    assert_eq!(events(&fixture, second), "0");
}

#[test]
fn a_report_does_not_reach_an_item_that_moved_to_another_project() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_report_does_not_reach_an_item_that_moved_to_another_project",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_done_source(&fixture);
    report(&fixture, "lead", "First report.").unwrap();
    fixture.sql("UPDATE items SET project='else' WHERE key='demo:SRC-REGRESSION-1'");
    let refused = report(&fixture, "lead", "Second report.").unwrap_err();
    assert!(refused.starts_with("forbidden"), "{refused}");
    assert_eq!(incidents(&fixture, CHILD), ["First report."]);
}

#[test]
fn a_rehomed_slice_keeps_its_slice_parent() {
    let Some(py) = interpreter_for(module_path!(), "a_rehomed_slice_keeps_its_slice_parent") else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let slice = json!({"project":"demo","id":"SRC","under":"GOAL","slice_parent":"LAMPS",
        "title":"Ring the bell","done_criteria":"The bell rings.",
        "description":"Why: silent.\nHow: ring it."});
    fixture
        .call("create_items", "router", &[json!([slice])])
        .unwrap();
    let moved = json!([{"op":"rehome","key":SRC,"new_project":"else"}]);
    fixture.call("apply_ops", "router", &[moved]).unwrap();
    finish(&fixture, &["else:SRC"]);
    // No order is promised for the two creation events: read the rehomed one first.
    fixture.sql("PRAGMA reverse_unordered_selects=ON");
    let reply = report(&fixture, "router", "First report.").unwrap();
    assert_eq!(reply["key"], "else:SRC-REGRESSION-1");
    let created = fixture.text_of(
        "SELECT payload FROM events WHERE key='else:SRC-REGRESSION-1' AND type='item_created'",
    );
    assert!(created.contains("demo:LAMPS"), "{created}");
}

#[test]
fn a_report_that_names_a_review_model_is_still_filed() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_report_that_names_a_review_model_is_still_filed",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_done_source(&fixture);
    let names = py
        .module("plangraph.keeper.store_tiers")
        .unwrap()
        .method("_review_model_names", &[])
        .unwrap();
    let names = py
        .module("builtins")
        .unwrap()
        .method("sorted", &[&names])
        .unwrap();
    let names: Vec<String> = names.decode_json().unwrap();
    let text = format!("Reviewed by {} and it is silent again.", names[0]);
    report(&fixture, "lead", &text).unwrap();
    assert_eq!(incidents(&fixture, CHILD), [text.as_str()]);
    let description = fixture.show(CHILD)["description"].to_string();
    assert!(
        description.contains("this item's incidents"),
        "{description}"
    );
}

static DROP_LATER: MethodDef = method(c"test_lose_in_the_write", lose_in_the_write);

/// Let the role check pass and take the session away from a later call of the same report.
/// The role check is the last one before the write transaction opens.
unsafe extern "C" fn lose_in_the_write(payload: Raw, _: Raw) -> Raw {
    invoke(payload, std::ptr::null_mut(), |py, plan, _| {
        let store = plan.tuple_at(0)?;
        let name: String = py.decode(&plan.tuple_at(1)?)?;
        store.set(&name, &plan.tuple_at(2)?)?;
        py.module("builtins")?.attr("None").map(Some)
    })
}

#[test]
fn a_lost_connection_keeps_its_own_class() {
    let Some(py) = interpreter_for(module_path!(), "a_lost_connection_keeps_its_own_class") else {
        return;
    };
    // The first read inside the transaction, and the last check after the child is written.
    for name in ["_item", "_final_validation"] {
        let fixture = Fixture::bound(&py);
        with_done_source(&fixture);
        let plan = py.arguments(&[&fixture.store, &py.text(name).unwrap(), &lost_call(&py)]);
        let later = py.scoped_callable(&DROP_LATER, &plan.unwrap()).unwrap();
        fixture.store.set("_require_role", &later).unwrap();
        let failed = report(&fixture, "lead", "First report.").unwrap_err();
        assert_eq!(failed, "ConnectionLost: statement", "{name}");
        assert_eq!(events(&fixture, CHILD), "0", "{name}");
        let rows = fixture
            .text_of("SELECT CAST(COUNT(*) AS TEXT) FROM items WHERE key='demo:SRC-REGRESSION-1'");
        assert_eq!(rows, "0", "{name}");
    }
}

static FORGET: MethodDef = method(c"test_fail_after_a_class_change", fail_after_a_class_change);

/// Change the Store class and then fail: CPython looks the class up afresh after that, and such a
/// lookup made while the failure waits drops it.
unsafe extern "C" fn fail_after_a_class_change(payload: Raw, _: Raw) -> Raw {
    invoke(payload, std::ptr::null_mut(), |py, plan, _| {
        plan.tuple_at(0)?.set("changed_by_the_test", &py.int(1)?)?;
        plan.tuple_at(1)?.call_preserving_error(&[], || Ok(()))
    })
}

#[test]
fn a_failure_in_the_write_is_not_dropped_on_the_way_out() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_failure_in_the_write_is_not_dropped_on_the_way_out",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_done_source(&fixture);
    let class = fixture.store.attr("__class__").unwrap();
    let plan = py.arguments(&[&class, &lost_call(&py)]).unwrap();
    let fail = py.scoped_callable(&FORGET, &plan).unwrap();
    fixture.store.set("_may_manage", &fail).unwrap();
    let failed = report(&fixture, "lead", "First report.").unwrap_err();
    assert_eq!(failed, "ConnectionLost: statement");
    assert_eq!(events(&fixture, CHILD), "0");
}

/// Write the spec packet of `id` with one item prerequisite, and commit it.
fn packet(root: &Path, id: &str, needs: &str) {
    let binary = std::env::var_os("PG_KEEPER_POLICY_BIN").unwrap();
    let plan = format!(
        "items: [{{id: {id}, title: Fixture, evidence_after_deploy: fixture, files: [src/lib.rs], \
         checks: [{{test: 'cargo target fixture::sample', entry: src/lib.rs, result: Sample, \
         command: sample}}]}}]\n"
    );
    std::fs::write(root.join("plan.yaml"), plan).unwrap();
    let mut command = std::process::Command::new(binary);
    pg_worker_core::git_test_support::configure(&mut command, root);
    let output = command
        .env("PLANGRAPH_ENV_FILE", root.join("fixture.env"))
        .args(["spec", "start", &format!("demo:{id}"), ".", "plan.yaml"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let card_path = root.join(format!("docs/specs/{id}.card.yaml"));
    let prose_path = root.join(format!("docs/specs/{id}.md"));
    let original = std::fs::read(&card_path).unwrap();
    let mut card: Value = serde_json::from_slice(&original).unwrap();
    card["prerequisites"] = json!([{"kind":"item","key":needs},
        {"kind":"held_at_dispatch","value":false}]);
    let card = card.to_string();
    let prose = std::fs::read_to_string(&prose_path)
        .unwrap()
        .replace(
            "- Held at dispatch false",
            &format!("- Item {needs}\n- Held at dispatch false"),
        )
        .replace(&sha256_bytes(&original), &sha256_bytes(card.as_bytes()));
    std::fs::write(card_path, card).unwrap();
    std::fs::write(prose_path, prose).unwrap();
    git(root, &["add", "docs"]);
    git(root, &["commit", "-qm", "packet"]);
}

/// Run git in `root` with the isolation of the other git fixtures.
fn git(root: &Path, args: &[&str]) {
    let mut command = std::process::Command::new("git");
    pg_worker_core::git_test_support::configure(&mut command, root);
    let status = command
        .args([
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// Register `root` as the spec repository of `demo`, with a fresh work index.
fn register(fixture: &Fixture<'_>, root: &Path) {
    let py = fixture.py;
    let repositories = json!({"demo": {"path":root,"ref":"refs/heads/main"}});
    let adapter = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .attr("GitAdapter")
        .unwrap()
        .call(&[&py.json(&repositories).unwrap()], &[])
        .unwrap();
    let cache = py.dict().unwrap();
    let key = py.arguments(&[
        &py.json(&root).unwrap(),
        &py.text("refs/heads/main").unwrap(),
    ]);
    let clock = py.module("time").unwrap().method("monotonic", &[]).unwrap();
    let index = json!({"ref":"refs/heads/main","origin_stale":false});
    let cached = py.arguments(&[&clock, &py.json(&index).unwrap()]);
    cache
        .method("__setitem__", &[&key.unwrap(), &cached.unwrap()])
        .unwrap();
    adapter.set("_context_work_index", &cache).unwrap();
    fixture
        .store
        .attr("ctx")
        .unwrap()
        .set("git", &adapter)
        .unwrap();
}

#[test]
fn a_child_with_a_packet_of_its_own_links_it_and_takes_its_prerequisites() {
    let Some(py) = interpreter_with(
        module_path!(),
        "a_child_with_a_packet_of_its_own_links_it_and_takes_its_prerequisites",
        |child| {
            let policy = crate::test_python::cargo_binary("plangraph")
                .expect("build the checkout's plangraph binary for the spec packet fixture");
            child.env("PG_KEEPER_POLICY_BIN", std::path::absolute(policy).unwrap());
        },
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_done_source(&fixture);
    let root = fixture.root.path().join("specs");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init", "-qb", "main"]);
    git(&root, &["commit", "--allow-empty", "-qm", "base"]);
    packet(&root, "SRC-REGRESSION-1", "demo:LAMPS");
    register(&fixture, &root);
    report(&fixture, "lead", "First report.").unwrap();
    let child = fixture.show(CHILD);
    assert_eq!(child["design_ref"], "docs/specs/SRC-REGRESSION-1.md");
    assert_eq!(
        child["depends_on"],
        json!([{"key":"demo:LAMPS","state":"open"}])
    );
    // A prerequisite that would close a circle cannot be kept, so the child is not filed.
    finish(&fixture, &[CHILD]);
    packet(&root, "SRC-REGRESSION-2", "demo:GOAL");
    let message = report(&fixture, "lead", "Back again.").unwrap_err();
    assert!(message.contains("cycle"), "{message}");
    assert_eq!(events(&fixture, "demo:SRC-REGRESSION-2"), "0");
    // A set that fails verification, as another project's does, gives no link at all.
    let card = root.join("docs/specs/SRC-REGRESSION-2.card.yaml");
    let changed = std::fs::read_to_string(&card).unwrap() + "\n";
    std::fs::write(card, changed).unwrap();
    git(&root, &["add", "docs"]);
    git(&root, &["commit", "-qm", "unverified"]);
    report(&fixture, "lead", "Once more.").unwrap();
    assert_eq!(
        fixture.show("demo:SRC-REGRESSION-2")["design_ref"],
        Value::Null
    );
}

#[test]
fn the_keeper_client_takes_the_reply_and_two_reports_share_one_item() {
    let Some(py) = interpreter_for(
        module_path!(),
        "the_keeper_client_takes_the_reply_and_two_reports_share_one_item",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_done_source(&fixture);
    let hash = py
        .module("plangraph.keeper.auth")
        .unwrap()
        .method("hash_token", &[&py.text("test-token").unwrap()])
        .unwrap();
    let update = py
        .text("UPDATE principals SET token_sha256=? WHERE name='lead'")
        .unwrap();
    let values = py.arguments(&[&hash]).unwrap();
    fixture.conn.method("execute", &[&update, &values]).unwrap();
    let builtins = py.module("builtins").unwrap();
    let config = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(
            &[],
            &[
                ("db", &builtins.attr("None").unwrap()),
                ("db_options", &py.dict().unwrap()),
            ],
        )
        .unwrap();
    let address = py.arguments(&[&py.text("127.0.0.1").unwrap(), &py.int(0).unwrap()]);
    let server = py
        .module("plangraph.keeper.api")
        .unwrap()
        .attr("KeeperHTTPServer")
        .unwrap()
        .call(&[&address.unwrap(), &fixture.store, &config], &[])
        .unwrap();
    let port: u16 = server
        .attr("server_address")
        .unwrap()
        .tuple_at(1)
        .unwrap()
        .decode_json()
        .unwrap();
    let thread = py
        .module("threading")
        .unwrap()
        .attr("Thread")
        .unwrap()
        .call(&[], &[("target", &server.attr("serve_forever").unwrap())])
        .unwrap();
    thread.method("start", &[]).unwrap();
    let token = fixture.root.path().join("token");
    std::fs::write(&token, "test-token").unwrap();
    let env = std::collections::BTreeMap::from([
        ("PG_URL".to_owned(), format!("http://127.0.0.1:{port}")),
        ("PG_TOKEN_FILE".to_owned(), token.display().to_string()),
    ]);
    // Without the interpreter lock here the server's threads can answer.
    let answers = py.native(|| {
        std::thread::scope(|scope| {
            ["The bell is silent.", "The bell rings twice."]
                .map(|text| {
                    let env = &env;
                    scope.spawn(move || crate::ci_watch::keeper::http(env)?.incident(SRC, text))
                })
                .map(|report| report.join().unwrap())
        })
    });
    server.method("shutdown", &[]).unwrap();
    server.method("server_close", &[]).unwrap();
    assert_eq!(answers, [Ok(()), Ok(())]);
    assert_eq!(incidents(&fixture, CHILD).len(), 2);
    assert!(fixture
        .call("show", "router", &[json!("demo:SRC-REGRESSION-2")])
        .is_err());
}

static BOUND: MethodDef = kw_method(c"test_daemon_run", daemon_run);

/// Stand in for the daemon's `run`: 0 when its Store class is already bound.
unsafe extern "C" fn daemon_run(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    let _ = (args, kwargs);
    invoke(payload, std::ptr::null_mut(), |py, _, _| {
        let class = py.module("plangraph.keeper.store")?.attr("Store")?;
        let partial = py.module("functools")?.attr("partialmethod")?;
        let builtins = py.module("builtins")?;
        let mut bound = true;
        for name in ["incident", "_create", "_edit"] {
            let attr = class.attr("__dict__")?.method("get", &[&py.text(name)?])?;
            bound &= builtins.method("isinstance", &[&attr, &partial])?.truth()?;
        }
        py.int((!bound).into()).map(Some)
    })
}

#[test]
fn the_daemon_binds_the_rules_before_it_serves() {
    let Some(py) = interpreter_for(
        module_path!(),
        "the_daemon_binds_the_rules_before_it_serves",
    ) else {
        return;
    };
    let daemon = py.module("plangraph.keeper.daemon").unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let run = py.scoped_callable(&BOUND, &none).unwrap();
    daemon.set("run", &run).unwrap();
    // The daemon reads the spec gate modes from the data of its config.
    let types = py.module("types").unwrap();
    let config = types.method("SimpleNamespace", &[]).unwrap();
    config.set("_data", &py.dict().unwrap()).unwrap();
    assert_eq!(py.run_daemon(&config, &py.dict().unwrap()), Ok(0));
}

/// Start through the production entry point: a server started without the rules fails here.
#[test]
fn serve_starts_the_server_with_the_rules_bound() {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let Some(py) = interpreter_with(
        module_path!(),
        "serve_starts_the_server_with_the_rules_bound",
        |child| {
            child.env_remove("PG_DSN");
            child.env_remove("PG_KEEPER_REQUIRE_DEPLOYMENT_SCHEMA");
        },
    ) else {
        return;
    };
    let daemon = py.module("plangraph.keeper.daemon").unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let run = py.scoped_callable(&BOUND, &none).unwrap();
    daemon.set("run", &run).unwrap();
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("keeper.json");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&config)
        .and_then(|mut file| file.write_all(b"{}"))
        .unwrap();
    let python = crate::test_python::command();
    let args: Vec<String> = [
        ("--config", config.as_path()),
        ("--cursor-state", &root.path().join("cursor")),
        ("--python", Path::new(python.get_program())),
    ]
    .into_iter()
    .flat_map(|(flag, path)| [flag.to_owned(), path.to_str().unwrap().to_owned()])
    .collect();
    assert_eq!(serve(&args), 0);
}
