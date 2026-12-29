//! Verify the claim-only projection at the real authenticated Show dispatch seam.
use super::super::Python;
use super::{dispatch, interpreter_for, keeper_handler, Fixture, Object, KEY};
use serde_json::{json, Value};

#[test]
fn show_with_issuance_disabled_and_claim_roster_use_the_committed_view() {
    let Some(py) = interpreter_for(
        module_path!(),
        "show_with_issuance_disabled_and_claim_roster_use_the_committed_view",
    ) else {
        return;
    };
    let py = &py;
    let fixture = Fixture::unbound(py);
    super::start_daemon_with_rules_without_serving(py, &json!({"spawner_claims_enabled":false}));
    let epoch = fixture
        .call("claim", "lead", &[json!(KEY), json!(3600)])
        .unwrap()["epoch"]
        .clone();
    fixture.call("create_items", "router", &[json!([
        {"project":"demo","id":"GOAL2","kind":"goal","title":"Second harbour","depends_on":["SECOND"]},
        {"project":"demo","id":"SECOND","title":"Second lamp",
         "done_criteria":"The second lamp lights.","description":"Why: dark.\nHow: light the second lamp."}
    ])]).unwrap();
    fixture
        .call("claim", "lead", &[json!("demo:SECOND"), json!(3600)])
        .unwrap();
    fixture.sql("INSERT INTO evidence(key,epoch,kind,ref,verified,detail,at) VALUES ('demo:LAMPS',1,'note','{}',1,hex(zeroblob(600000)),'2030-01-01T00:00:00Z')");
    let lead = fixture.principal("lead");
    let full = dispatch(
        &fixture,
        &lead,
        "_read",
        &[
            &py.text("show").unwrap(),
            &py.text("").unwrap(),
            &py.json(&json!({"key":[KEY],"fmt":["json"]})).unwrap(),
        ],
    )
    .unwrap();
    assert_eq!(full[0]["claimed_by"], "lead");
    assert_eq!(full[0]["claim_binding_epoch"], epoch);
    assert!(full[0].get("claim_run_id").is_none());
    assert!(full[0]["evidence"][0]["detail"].as_str().unwrap().len() > 1_048_576);

    let file = fixture.root.path().join("committed.sqlite");
    let writer = connect(py, file.to_str().unwrap());
    fixture.conn.method("backup", &[&writer]).unwrap();
    execute(py, &writer, "PRAGMA journal_mode=WAL");
    let reader = connect(py, file.to_str().unwrap());
    execute(py, &reader, "BEGIN");
    execute(py, &reader, "SELECT key FROM items")
        .method("fetchall", &[])
        .unwrap();
    execute(
        py,
        &writer,
        "UPDATE items SET state='open', claimed_by=NULL, lease_until=NULL WHERE key='demo:LAMPS'",
    );

    let view = py
        .module("copy")
        .unwrap()
        .method("copy", &[&fixture.store])
        .unwrap();
    view.set("conn", &reader).unwrap();
    let audit = py
        .module("unittest.mock")
        .unwrap()
        .attr("Mock")
        .unwrap()
        .call(&[], &[])
        .unwrap();
    view.set("_audit", &audit).unwrap();
    let handler = keeper_handler(py, &fixture);
    let read = handler.attr("_read").unwrap();
    let verb = py.text("show").unwrap();
    let extra = py.text("").unwrap();
    let query = py
        .json(&json!({"claim_roster":["1"],"key":[KEY,"demo:SECOND"]}))
        .unwrap();
    let args = [&verb, &extra, &query, &lead];
    let snapshot: Value = read
        .call(&args, &[("store", &view)])
        .unwrap()
        .decode_json()
        .unwrap();
    let compact = snapshot[0]["claims"].as_array().unwrap();
    assert_eq!(compact.len(), 2);
    assert_eq!(compact[0]["claim_binding_epoch"], epoch);
    assert!(compact
        .iter()
        .all(|row| row["claimed_by"] == "lead" && row.get("evidence").is_none()));
    assert!(serde_json::to_vec(&snapshot).unwrap().len() < 1024);
    execute(py, &reader, "COMMIT");
    let current: Value = read
        .call(&args, &[("store", &view)])
        .unwrap()
        .decode_json()
        .unwrap();
    assert_eq!(current[0]["claims"][0]["state"], "open");
    assert!(current[0]["claims"][0].get("claim_binding_epoch").is_none());
    assert_eq!(current[0]["claims"][1]["claimed_by"], "lead");
    assert!(read
        .call_preserving_error(&args, || Ok(()))
        .unwrap()
        .is_none());
    assert!(py.exception_summary().unwrap().contains("committed"));
}

fn connect<'py>(py: &'py Python, file: &str) -> Object<'py> {
    let sqlite = py.module("sqlite3").unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let conn = sqlite
        .attr("connect")
        .unwrap()
        .call(&[&py.text(file).unwrap()], &[("isolation_level", &none)])
        .unwrap();
    conn.set("row_factory", &sqlite.attr("Row").unwrap())
        .unwrap();
    conn
}

fn execute<'py>(py: &'py Python, conn: &Object<'py>, sql: &str) -> Object<'py> {
    conn.method("execute", &[&py.text(sql).unwrap()]).unwrap()
}
