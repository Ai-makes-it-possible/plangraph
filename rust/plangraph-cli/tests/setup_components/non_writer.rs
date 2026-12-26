use super::Fixture;
use serde_json::{json, Value};
use std::fs;

/// Keep the general setup tests on a registered reviewer with no writer work.
pub(super) fn register(fixture: &Fixture, id: &str, keeper: bool, copy: bool) -> Value {
    let mut registry = fixture.registry(id, keeper, copy);
    let host = &mut registry["hosts"][0];
    host["roles"] = json!(["review"]);
    host["caps"]["max_writers"] = json!(0);
    fs::write(fixture.config.join("hosts.json"), registry.to_string()).unwrap();
    registry
}
