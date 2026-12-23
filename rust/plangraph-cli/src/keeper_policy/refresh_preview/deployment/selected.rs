//! Integration-test entry: HTTP has no snapshot selectors yet, so they are read at the store.
use super::admin::admin_python;
use serde_json::Value;

/// One selected field of the closed items, with effective counts, through the native bindings.
pub fn selected_snapshot(schema: &str, field: &str) -> Result<Value, String> {
    let py = admin_python()?;
    py.bind_deployment()?;
    let schema = py.text(schema)?;
    let conn = py
        .module("plangraph.keeper.db")?
        .attr("open_db")?
        .call(&[&schema], &[("schema", &schema)])?;
    let store = py
        .module("plangraph.keeper.store")?
        .attr("Store")?
        .call(&[&conn], &[])?;
    let reply = store.attr("_snapshot")?.call(
        &[&py.int(0)?],
        &[("fields", &py.text(field)?), ("closed", &py.text("1")?)],
    )?;
    let reply = reply.decode_json();
    conn.method("close", &[])?;
    reply
}
