//! Name each lane and its class in the reply of a close.
use super::super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use serde_json::{json, Map, Value};
use std::{cell::RefCell, collections::BTreeMap};

static CLOSE: MethodDef = method(c"native_close_lanes", close_merged);
static PAGE: MethodDef = method(c"native_close_page_lanes", close_page);

thread_local! {
    /// The classes read for each item by the request running on this thread.
    static SEEN: RefCell<BTreeMap<String, Vec<Value>>> = RefCell::default();
}

/// Wrap the manual close verb and the merged page route. The committed-reader route installed
/// after this one calls the page route, so both readers name their lanes.
pub(super) fn bind(py: &Python) -> Result<()> {
    let routes = py.module("plangraph.keeper.api_routes")?;
    let verbs = routes.attr("ROUTER_VERBS")?;
    let name = py.text("close_merged")?;
    let verb = verbs.method("__getitem__", &[&name])?;
    verbs.method("__setitem__", &[&name, &py.scoped_callable(&CLOSE, &verb)?])?;
    let page = routes.attr("_close_merged_auto")?;
    routes.set("_close_merged_auto", &py.scoped_callable(&PAGE, &page)?)
}

/// Keep the classes of an item's lanes until the reply that names them is built.
pub(in super::super::super) fn record(key: String, lanes: Vec<Value>) {
    SEEN.with(|seen| seen.borrow_mut().insert(key, lanes));
}

/// Name each lane and its class in a finished close pass. A row that is an object carries its
/// lanes; rows that are bare item keys keep their shape and are named in `closed_lanes`.
pub(in super::super::super) fn annotate(report: &mut Value) {
    let mut bare = Map::new();
    for list in ["closed", "would_close"] {
        // `get_mut`: indexing would add the missing list to the reply as `null`.
        let rows = report.get_mut(list).and_then(Value::as_array_mut);
        for row in rows.into_iter().flatten() {
            if let Some(key) = row.as_str() {
                if let Some(lanes) = take(key) {
                    bare.insert(key.to_owned(), json!(lanes));
                }
            } else if let Some(lanes) = row["key"].as_str().and_then(take) {
                row["lanes"] = json!(lanes);
            }
        }
    }
    if !bare.is_empty() {
        report["closed_lanes"] = Value::Object(bare);
    }
}

/// Drop what a finished request read but did not report: the next one starts empty.
pub(in super::super::super) fn forget() {
    SEEN.with(|seen| seen.borrow_mut().clear());
}

fn take(key: &str) -> Option<Vec<Value>> {
    SEEN.with(|seen| seen.borrow_mut().remove(key))
}

/// Add the lane classes to the reply of the manual close.
unsafe extern "C" fn close_merged(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let key = args
            .tuple_at(2)?
            .method("get", &[&py.text("key")?])?
            .decode_json::<Value>()?;
        let key = key.as_str().unwrap_or_default();
        take(key);
        let Some(reply) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        if let Some(lanes) = take(key) {
            reply.method("__setitem__", &[&py.text("lanes")?, &py.json(&lanes)?])?;
        }
        Ok(Some(reply))
    })
}

/// Add the lane classes to the rows of one page of the merged close.
unsafe extern "C" fn close_page(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        forget();
        let Some(reply) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        named(py, reply).map(Some)
    })
}

fn named<'py>(py: &'py Python, reply: Object<'py>) -> Result<Object<'py>> {
    let read: Value = reply.decode_json()?;
    let mut report = read.clone();
    annotate(&mut report);
    if report == read {
        return Ok(reply);
    }
    py.json(&report)
}
