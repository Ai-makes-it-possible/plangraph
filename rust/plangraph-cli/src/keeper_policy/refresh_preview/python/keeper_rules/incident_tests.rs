//! A defect that returns after its item is done gets a linked item of its own.
use super::super::batch::{invoke, method};
use super::super::spec_prerequisites::kw_method;
use super::fixture::Fixture;
use super::{MethodDef, Raw};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
use serde_json::{json, Value};

const SOURCE: &str = "demo:SOURCE";
const CHILD: &str = "demo:SOURCE-REGRESSION-1";

/// A done lane under the goal that names a spec.
fn with_done_source(fixture: &Fixture<'_>) {
    fixture
        .call(
            "create_items",
            "router",
            &[
                json!([{"project":"demo","id":"SOURCE","under":"GOAL","title":"Ring the bell",
                "design_ref":"docs/specs/SOURCE.md","done_criteria":"The bell rings.",
                "description":"Why: silent.\nHow: ring it."}]),
            ],
        )
        .unwrap();
    fixture.sql("UPDATE items SET state='done' WHERE key='demo:SOURCE'");
}

fn report(fixture: &Fixture<'_>, who: &str, text: &str) -> Result<Value, String> {
    fixture.call("incident", who, &[json!(SOURCE), json!(text)])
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
    let before = fixture.show(SOURCE);
    let reply = report(&fixture, "lead", "The bell is silent again.").unwrap();
    assert_eq!(reply["key"], CHILD);
    assert_eq!(reply["regression_of"], SOURCE);
    let child = fixture.show(CHILD);
    assert_eq!(child["state"], "open");
    assert_eq!(child["regression_of"], SOURCE);
    assert_eq!(child["corrects"], SOURCE);
    assert_eq!(child["design_ref"], "docs/specs/SOURCE.md");
    let description = child["description"].as_str().unwrap();
    assert!(
        description.contains("Why: The bell is silent again."),
        "{description}"
    );
    let parents = fixture.show("demo:GOAL")["depends_on"].to_string();
    assert!(parents.contains(CHILD), "{parents}");
    assert_eq!(incidents(&fixture, CHILD), ["The bell is silent again."]);
    let mut after = fixture.show(SOURCE);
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
    fixture.sql("UPDATE items SET state='claimed' WHERE key='demo:SOURCE-REGRESSION-1'");
    assert_eq!(
        report(&fixture, "lead", "Third report.").unwrap()["key"],
        CHILD
    );
    assert_eq!(
        incidents(&fixture, CHILD),
        ["First report.", "Second report.", "Third report."]
    );
    assert!(fixture
        .call("show", "router", &[json!("demo:SOURCE-REGRESSION-2")])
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
    fixture.sql("UPDATE items SET state='done' WHERE key='demo:SOURCE-REGRESSION-1'");
    let second = report(&fixture, "lead", "Back once more.").unwrap();
    assert_eq!(second["key"], "demo:SOURCE-REGRESSION-2");
    assert_eq!(fixture.show(CHILD)["regression_of"], SOURCE);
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
    refused("other", &[json!(SOURCE), json!("Not mine.")], "forbidden");
    refused("lead", &[json!(SOURCE), json!(" ")], "validation");
    refused(
        "lead",
        &[json!(SOURCE), json!("Bad link."), json!("file:///tmp/x")],
        "validation",
    );
    assert!(fixture.call("show", "router", &[json!(CHILD)]).is_err());
    fixture.sql("UPDATE items SET state='cancelled' WHERE key='demo:SOURCE'");
    refused("lead", &[json!(SOURCE), json!("Too late.")], "bad_state");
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
fn the_new_item_takes_the_goal_of_its_source_and_keeps_it_when_the_goal_is_over() {
    let Some(py) = interpreter_for(
        module_path!(),
        "the_new_item_takes_the_goal_of_its_source_and_keeps_it_when_the_goal_is_over",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_two_goals(&fixture);
    report(&fixture, "lead", "First report.").unwrap();
    let depends = |key: &str| fixture.show(key)["depends_on"].to_string();
    assert!(depends("demo:GOAL").contains(CHILD));
    assert!(!depends("demo:EARLY").contains(CHILD));
    // Every goal is done: the report still gets its item, under the goal of the source.
    fixture.sql("UPDATE items SET state='done' WHERE key IN ('demo:GOAL','demo:EARLY')");
    fixture.sql("UPDATE items SET state='done' WHERE key='demo:SOURCE-REGRESSION-1'");
    let reply = report(&fixture, "lead", "Back again.").unwrap();
    let second = reply["key"].as_str().unwrap();
    assert_eq!(second, "demo:SOURCE-REGRESSION-2");
    assert!(depends("demo:GOAL").contains(second));
    assert_eq!(fixture.show("demo:GOAL")["state"], "done");
    assert_eq!(incidents(&fixture, second), ["Back again."]);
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
    fixture.sql("UPDATE items SET project='else' WHERE key='demo:SOURCE-REGRESSION-1'");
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
    with_done_source(&fixture);
    // The source was created as a slice of LAMPS under an earlier key.
    fixture.sql(
        "UPDATE events SET key='demo:FIRST-NAME', \
         payload=json_set(payload,'$.slice_parent','demo:LAMPS') \
         WHERE key='demo:SOURCE' AND type='item_created'",
    );
    fixture.sql(
        "INSERT INTO aliases(old_key,new_key,ts) VALUES('demo:FIRST-NAME','demo:SOURCE',\
         '2030-01-01T00:00:00Z')",
    );
    report(&fixture, "lead", "First report.").unwrap();
    let created = fixture.text_of(
        "SELECT payload FROM events WHERE key='demo:SOURCE-REGRESSION-1' AND type='item_created'",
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

static LOSE: MethodDef = method(c"test_lost_connection", lose);

/// Stand in for a database call whose session is gone.
unsafe extern "C" fn lose(payload: Raw, _: Raw) -> Raw {
    invoke(payload, std::ptr::null_mut(), |py, error, _| {
        let class = error.attr("__class__")?;
        unsafe { (py.0.set_exception)(class.value, error.value) };
        Ok(None)
    })
}

#[test]
fn a_lost_connection_keeps_its_own_class() {
    let Some(py) = interpreter_for(module_path!(), "a_lost_connection_keeps_its_own_class") else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_done_source(&fixture);
    let lost = py
        .module("plangraph.keeper.errors")
        .unwrap()
        .method("ConnectionLost", &[&py.text("statement").unwrap()])
        .unwrap();
    let read = py.scoped_callable(&LOSE, &lost).unwrap();
    fixture.store.set("_all_items", &read).unwrap();
    let failed = report(&fixture, "lead", "First report.").unwrap_err();
    assert_eq!(failed, "ConnectionLost: statement");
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
                    scope.spawn(move || crate::ci_watch::keeper::http(env)?.incident(SOURCE, text))
                })
                .map(|report| report.join().unwrap())
        })
    });
    server.method("shutdown", &[]).unwrap();
    server.method("server_close", &[]).unwrap();
    assert_eq!(answers, [Ok(()), Ok(())]);
    assert_eq!(incidents(&fixture, CHILD).len(), 2);
    assert!(fixture
        .call("show", "router", &[json!("demo:SOURCE-REGRESSION-2")])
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
    let settings = py.dict().unwrap();
    assert_eq!(py.run_daemon(&settings, &settings), Ok(0));
}
