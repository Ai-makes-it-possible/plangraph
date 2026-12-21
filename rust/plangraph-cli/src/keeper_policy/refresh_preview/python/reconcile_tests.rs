//! Verify the watched route, lock boundary and timing in the installed Keeper dispatcher.
use super::{
    batch::{invoke, method},
    MethodCall, MethodDef, Python, Raw, Result,
};
use serde_json::{json, Value};

static OBSERVE: MethodDef = method(c"test_reconcile_observe", observe);
static ALERT: MethodDef = method(c"test_reconcile_alert", alert);

static SELECT: MethodDef = MethodDef {
    name: c"test_select_merge_delivery".as_ptr(),
    call: MethodCall { keywords: select },
    flags: 0x0001 | 0x0002,
    doc: std::ptr::null(),
};
static APPLY: MethodDef = method(c"test_apply_merge_delivery", apply);

/// Prove slow report work can acquire the writer lock and subsequent reads reuse the index.
pub(in super::super) fn exercise_watched_report(py: &Python) -> Result<()> {
    let timing = py.module("plangraph.keeper.timing")?;
    let builtins = py.module("builtins")?;
    let none = builtins.attr("None")?;
    let class = py.module("types")?.attr("SimpleNamespace")?;
    let mock = py.module("unittest.mock")?.attr("Mock")?;
    let lock = py.module("threading")?.method("Lock", &[])?;
    let output = mock.call(&[], &[])?;
    let original = timing.attr("_output")?;
    timing.set("_output", &output)?;
    let result = (|| {
        let index = py.json(&json!({"demo":{"target":"fixture"}}))?;
        let view = class.call(&[], &[])?;
        let report = py.json(&json!({
            "closed":[], "listed":[], "would_close":[], "scan_errors":{},
            "merged_not_done":0, "next_after":null,
        }))?;
        let close = mock.call(&[], &[("return_value", &report)])?;
        view.set("close_merged_auto", &close)?;
        let payload = py.arguments(&[&view, &index, &lock])?;
        view.set(
            "_add_decision_reconcile_rows",
            &py.scoped_callable(&OBSERVE, &payload)?,
        )?;
        let watcher = mock.call(&[], &[("side_effect", &py.scoped_callable(&ALERT, &lock)?)])?;
        let store = class.call(&[], &[("_watch_merged_open", &watcher)])?;
        let reader = py.module("contextlib")?.method("nullcontext", &[&view])?;
        let reader = mock.call(&[], &[("return_value", &reader)])?;
        let server = class.call(
            &[],
            &[
                ("store", &store),
                ("lock", &lock),
                ("read_path", &py.text("configured")?),
                ("read_store", &reader),
            ],
        )?;
        let routes = py.module("plangraph.keeper.api_routes")?;
        let refresh = routes.method("MergeRefresh", &[&server])?;
        refresh.set("state", &py.text("ready")?)?;
        refresh.set("expires_at", &py.int(i64::MAX)?)?;
        let bundle = py.dict()?;
        bundle.method("__setitem__", &[&py.text("_warmed")?, &index])?;
        refresh.set("_bundle", &bundle)?;
        server.set("merge_refresh", &refresh)?;
        super::reconcile::install(py, &server)?;
        super::request_rss::install(py)?;
        let handler = class.call(&[], &[("server", &server), ("_need", &none)])?;
        let dispatch = py
            .module("plangraph.keeper.api")?
            .attr("KeeperHandler")?
            .attr("_write")?;
        let verb = py.text("close_merged_auto")?;
        let body = py.json(&json!({"apply":false,"watch":true}))?;
        let kind = py.text("write")?;
        for _ in 0..2 {
            let timer = timing
                .attr("RequestTimer")?
                .call(&[&lock, &kind], &[("verb", &verb)])?;
            let watched = py.with(&timer, |_| {
                dispatch.call(&[&handler, &verb, &body, &none], &[])
            })?;
            assert_eq!(watched.decode_json::<Value>()?["alert"], false);
            assert!(!lock.method("locked", &[])?.truth()?);
            let args = output.attr("call_args")?.attr("args")?;
            let line = py.decode(&args.tuple_at(0)?)?;
            assert!(line.contains("request_timing") && line.contains("verb=close_merged_auto"));
            let hold = line
                .split_whitespace()
                .find_map(|field| field.strip_prefix("hold_ms="));
            assert!(
                hold.and_then(|value| value.parse::<u64>().ok())
                    .is_some_and(|ms| ms < 2_000),
                "{line}"
            );
            let rss = line
                .split_whitespace()
                .find_map(|field| field.strip_prefix("rss_delta_kib="));
            assert!(
                rss.and_then(|value| value.parse::<i64>().ok()).is_some(),
                "{line}"
            );
        }
        assert_eq!(close.attr("call_count")?.decode_json::<usize>()?, 2);
        assert_eq!(watcher.attr("call_count")?.decode_json::<usize>()?, 2);
        assert_eq!(refresh.attr("_bundle")?.value, none.value);
        assert_eq!(view.attr("_warmed")?.value, index.value);
        let apply = py.scoped_callable(&APPLY, &py.arguments(&[&store, &lock, &index])?)?;
        let apply = mock.call(&[], &[("side_effect", &apply)])?;
        store.set("_auto_close_one", &apply)?;
        store.set("_note_merged_parts", &py.select_page(&none)?)?;
        store.set("_check_principal", &py.select_page(&none)?)?;
        let select = py.scoped_callable(&SELECT, &py.arguments(&[&view, &lock, &report])?)?;
        close.set("side_effect", &select)?;
        let body = py.json(&json!({"apply":true}))?;
        let timer = timing
            .attr("RequestTimer")?
            .call(&[&lock, &kind], &[("verb", &verb)])?;
        py.with(&timer, |_| {
            dispatch.call(&[&handler, &verb, &body, &none], &[])
        })?;
        assert_eq!(apply.attr("call_count")?.decode_json::<usize>()?, 1);
        assert!(!lock.method("locked", &[])?.truth()?);
        assert!(!builtins
            .method("hasattr", &[&store, &py.text("_frozen_lanes")?])?
            .truth()?);

        Ok(())
    })();
    timing.set("_output", &original)?;
    result
}

/// Check the request dropped the writer lock before it examined the shared index.
unsafe extern "C" fn observe(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, _| {
        let view = payload.tuple_at(0)?;
        let index = payload.tuple_at(1)?;
        let lock = payload.tuple_at(2)?;
        let no = py.module("builtins")?.attr("False")?;
        if view.attr("_warmed")?.value != index.value || !lock.method("acquire", &[&no])?.truth()? {
            return Err("watched read lost its published index or held the writer lock".into());
        }
        lock.method("release", &[]).map(Some)
    })
}

/// Confirm the watcher persists its single alert observation under the writer lock.
unsafe extern "C" fn alert(lock: Raw, args: Raw) -> Raw {
    invoke(lock, args, |py, lock, _| {
        if !lock.method("locked", &[])?.truth()? {
            return Err("watcher alert executed outside the writer lock".into());
        }
        py.module("builtins")?.attr("False").map(Some)
    })
}

/// Walk a candidate under the reader before entering the applying callback.
unsafe extern "C" fn select(payload: Raw, args: Raw, _: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let lock = payload.tuple_at(1)?;
        if lock.method("locked", &[])?.truth()? {
            return Err("candidate scan held the writer lock".into());
        }
        let none = py.module("builtins")?.attr("None")?;
        payload
            .tuple_at(0)?
            .method("_auto_close_one", &[&args.tuple_at(0)?, &none])?;
        payload.tuple_at(2).map(Some)
    })
}

/// The authoritative transaction sees the same frozen bundle under the writer lock.
unsafe extern "C" fn apply(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, _| {
        let store = payload.tuple_at(0)?;
        let lock = payload.tuple_at(1)?;
        let index = payload.tuple_at(2)?;
        if !lock.method("locked", &[])?.truth()?
            || !store.attr("_frozen_lanes")?.truth()?
            || store.attr("_warmed")?.value != index.value
        {
            return Err("apply ran without its lock and published index".into());
        }
        py.module("builtins")?.attr("None").map(Some)
    })
}
