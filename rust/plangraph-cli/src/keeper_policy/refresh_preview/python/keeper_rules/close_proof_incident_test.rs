//! Send a real watch refusal through the production publication and incident checks.
use super::*;
use python::close_proof::{finish_with, incident_condition, report_incident, IncidentKeeper};
use serde_json::{json, Value};

const KEY: &str = "demo:LAMPS";

/// Only the transport is replaced. The same Keeper Store handles reads and writes.
struct LocalKeeper<'a, 'py> {
    fixture: &'a Fixture<'py>,
    handler: &'a python::Object<'py>,
}

impl IncidentKeeper for LocalKeeper<'_, '_> {
    fn show(&mut self, key: &str) -> python::Result<Option<Value>> {
        Ok(Some(self.fixture.show(key)))
    }

    fn incident_if_open(&self, key: &str, text: &str) -> python::Result<()> {
        let py = self.fixture.py;
        let args = py.arguments(&[
            self.handler,
            &py.text("incident")?,
            &py.json(&json!({"key": key, "text": text, "if_open": true}))?,
            &self.fixture.principal("router"),
        ])?;
        if let Some(reason) = incident_condition(py, &args)? {
            return Err(reason);
        }
        self.fixture
            .call("incident", "router", &[json!(key), json!(text)])?;
        Ok(())
    }
}

/// Two observations of the same failed watch produce one incident on the active item.
pub(super) fn assert_one_incident(fixture: &Fixture<'_>, prepared: impl Fn() -> Prepared) {
    let py = fixture.py;
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let context = py
        .module("contextlib")
        .unwrap()
        .method("nullcontext", &[&fixture.store])
        .unwrap();
    let read = mock.call(&[], &[("return_value", &context)]).unwrap();
    let namespace = py.module("types").unwrap().attr("SimpleNamespace").unwrap();
    let server = namespace
        .call(&[], &[("read_store", &read), ("store", &fixture.store)])
        .unwrap();
    let handler = namespace.call(&[], &[("server", &server)]).unwrap();
    let key = py.text(KEY).unwrap();
    for _ in 0..2 {
        let row = fixture.store.method("_item", &[&key]).unwrap();
        let mut prepared = prepared();
        prepared.row = row.decode_json().unwrap();
        python::close_proof::fixture_prepared(KEY, prepared);
        let refusal = python::close_proof::evaluate(py, &fixture.store, &row, true).unwrap();
        assert!(refusal.unwrap().contains("Release reports ready"));
        let reported = std::cell::Cell::new(false);
        finish_with(py, &handler, |publication| {
            reported.set(true);
            report_incident(publication, || {
                Ok(LocalKeeper {
                    fixture,
                    handler: &handler,
                })
            })
        })
        .unwrap();
        assert!(
            reported.get(),
            "the watch failure did not reach the reporter"
        );
    }
    let row = fixture.show(KEY);
    assert_eq!(row["state"], "in_review");
    assert_eq!(row["incidents"].as_array().unwrap().len(), 1);
    assert!(row["incidents"][0]["text"]
        .as_str()
        .unwrap()
        .contains("install watch"));

    fixture.sql("UPDATE items SET state='done' WHERE key='demo:LAMPS'");
    let keeper = LocalKeeper {
        fixture,
        handler: &handler,
    };
    assert_eq!(
        keeper
            .incident_if_open(KEY, "A late watch failure")
            .unwrap_err(),
        "conditional incident requires an active item",
    );
}
