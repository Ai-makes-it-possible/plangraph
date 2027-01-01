//! Both close replies and the scheduled report name the lanes with their classes.
use super::{
    super::{annotate, invoke, MethodCall, MethodDef, Python, Raw},
    adapter, guard, leftover_lanes,
};
use crate::keeper_policy::refresh_preview::daemon::test_support;
use serde_json::{json, Value};
use std::ptr;

static STAND_IN: MethodDef = MethodDef {
    name: c"stand_in_close".as_ptr(),
    call: MethodCall { keywords: stand_in },
    flags: 0x0001 | 0x0002, // METH_VARARGS | METH_KEYWORDS
    doc: ptr::null(),
};

/// A store whose close reports the lanes the shared observation leaves open.
unsafe extern "C" fn stand_in(git: Raw, args: Raw, _kwargs: Raw) -> Raw {
    invoke(git, args, |py, git, args| {
        let key = args.tuple_at(1)?;
        let lanes: Value = py
            .module("plangraph.keeper.context_sources")?
            .method("open_lanes", &[&git, &py.text("demo")?, &key])?
            .decode_json()?;
        let open = lanes.as_array().is_some_and(Vec::is_empty);
        py.json(&json!({"key": key.decode_json::<Value>()?, "would_close": open}))
            .map(Some)
    })
}

static PAGE: MethodDef = MethodDef {
    name: c"stand_in_page".as_ptr(),
    call: MethodCall {
        keywords: stand_in_page,
    },
    flags: 0x0001 | 0x0002, // METH_VARARGS | METH_KEYWORDS
    doc: ptr::null(),
};

/// A page that closed the item, after reading its lanes.
unsafe extern "C" fn stand_in_page(git: Raw, args: Raw, _kwargs: Raw) -> Raw {
    invoke(git, args, |py, git, args| {
        let key = args.tuple_at(1)?;
        py.module("plangraph.keeper.context_sources")?
            .method("open_lanes", &[&git, &py.text("demo")?, &key])?;
        py.json(&json!({"closed": [{"key": key.decode_json::<Value>()?}], "would_close": []}))
            .map(Some)
    })
}

fn interpreter(name: &str) -> Option<Python> {
    test_support::interpreter_for(module_path!(), name)
}

/// The manual close reply names both lanes with their classes.
#[test]
fn close_reply_names_each_lane_with_its_class() {
    let Some(py) = interpreter("close_reply_names_each_lane_with_its_class") else {
        return;
    };
    let repo = leftover_lanes();
    let builtins = py.module("builtins").unwrap();
    // Only the store is a stand-in; the verb table and the observation are the real ones.
    let close = py.scoped_callable(&STAND_IN, &adapter(&py, &repo)).unwrap();
    let store = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[("close_merged", &close)])
        .unwrap();
    py.bind_lane_classification().unwrap();
    let none = builtins.attr("None").unwrap();
    let reply: Value = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .attr("ROUTER_VERBS")
        .unwrap()
        .method("__getitem__", &[&py.text("close_merged").unwrap()])
        .unwrap()
        .call(
            &[
                &store,
                &none,
                &py.json(&json!({"key": "demo:ITEM", "decision_id": "D-1"}))
                    .unwrap(),
                &none,
            ],
            &[],
        )
        .unwrap()
        .decode_json()
        .unwrap();
    assert_eq!(reply["would_close"], true, "{reply}");
    let classes: Vec<_> = reply["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|lane| {
            (
                lane["ref"].as_str().unwrap(),
                lane["class"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        classes,
        [
            ("lane/item-d6960", "superseded"),
            ("lane/item-spec", "merged")
        ]
    );
}

/// The paged close reply names the lanes on each row it closes.
#[test]
fn a_close_page_names_the_lanes_on_its_rows() {
    let Some(py) = interpreter("a_close_page_names_the_lanes_on_its_rows") else {
        return;
    };
    let repo = leftover_lanes();
    let routes = py.module("plangraph.keeper.api_routes").unwrap();
    // Only the page stands in: it asks the real observation and answers like one closed page.
    let page = py.scoped_callable(&PAGE, &adapter(&py, &repo)).unwrap();
    routes.set("_close_merged_auto", &page).unwrap();
    py.bind_lane_classification().unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let key = py.text("demo:ITEM").unwrap();
    let reply: Value = routes
        .attr("_close_merged_auto")
        .unwrap()
        .call(&[&none, &key, &none], &[])
        .unwrap()
        .decode_json()
        .unwrap();
    let lanes = &reply["closed"][0]["lanes"];
    assert_eq!(lanes[0]["class"], "superseded", "{reply}");
    assert_eq!(lanes[1]["class"], "merged", "{reply}");
}

/// The scheduled pass keeps its list of closed keys and names their lanes beside it.
#[test]
fn a_scheduled_report_names_the_lanes_of_closed_keys() {
    let Some(py) = interpreter("a_scheduled_report_names_the_lanes_of_closed_keys") else {
        return;
    };
    let repo = leftover_lanes();
    py.bind_lane_classification().unwrap();
    guard(&py, &repo).unwrap();
    let mut report = json!({"closed": ["demo:ITEM"], "would_close": []});
    annotate(&mut report);
    assert_eq!(report["closed"], json!(["demo:ITEM"]));
    let lanes = &report["closed_lanes"]["demo:ITEM"];
    assert_eq!(lanes[0]["class"], "superseded", "{report}");
    assert_eq!(lanes[1]["class"], "merged", "{report}");
}
