//! Exercise the installed dispatcher with committed-reader and writer-lock probes.
use super::{
    batch::{invoke, method},
    MethodCall, MethodDef, Object, Python, Raw, Result,
};
use serde_json::{json, Value};

static REPORT: MethodDef = MethodDef {
    name: c"test_reconcile_report".as_ptr(),
    call: MethodCall { keywords: report },
    flags: 0x0001 | 0x0002,
    doc: std::ptr::null(),
};
static ALERT: MethodDef = method(c"test_reconcile_alert", alert);

/// Verify report evaluation, index reuse and the cleanup of refused requests.
pub(in super::super) fn exercise_watched_report(py: &Python) -> Result<()> {
    let timing = py.module("plangraph.keeper.timing")?;
    super::request_rss::install(py)?;
    let mocks = py.module("unittest.mock")?;
    let output = mocks.method("Mock", &[])?;
    let patch = mocks
        .attr("patch")?
        .method("object", &[&timing, &py.text("_output")?, &output])?;
    py.with(&patch, |_| exercise_routes(py, &timing, &output))?;
    super::super::scope::tests::delivery::exercise_watched_landings(py);
    Ok(())
}

fn exercise_routes<'py>(py: &'py Python, timing: &Object<'py>, output: &Object<'py>) -> Result<()> {
    let builtins = py.module("builtins")?;
    let none = builtins.attr("None")?;
    let class = py.module("types")?.attr("SimpleNamespace")?;
    let mocks = py.module("unittest.mock")?;
    let mock = mocks.attr("Mock")?;
    let lock = py.module("threading")?.method("Lock", &[])?;
    let index = py.json(&json!({"demo":{"target":"fixture"}}))?;
    let view = class.call(&[], &[])?;
    let report_rows = py.json(&json!({
        "closed":[], "listed":[], "would_close":[], "scan_errors":{},
        "merged_not_done":0, "next_after":null,
    }))?;
    let watcher = mock.call(&[], &[("side_effect", &py.scoped_callable(&ALERT, &lock)?)])?;
    let store = class.call(&[], &[("_watch_merged_open", &watcher)])?;
    let payload = py.arguments(&[&view, &index, &lock, &report_rows, &store])?;
    let probe = py.scoped_callable(&REPORT, &payload)?;
    let close = mock.call(&[], &[("side_effect", &probe)])?;
    view.set("close_merged_auto", &close)?;
    view.set("_add_decision_reconcile_rows", &py.select_page(&none)?)?;
    let reader_context = mocks.attr("MagicMock")?.call(&[], &[])?;
    reader_context
        .attr("__enter__")?
        .set("return_value", &view)?;
    let reader = mock.call(&[], &[("return_value", &reader_context)])?;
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
    let handler = class.call(&[], &[("server", &server), ("_need", &none)])?;
    let dispatch = py
        .module("plangraph.keeper.api")?
        .attr("KeeperHandler")?
        .attr("_write")?;
    let verb = py.text("close_merged_auto")?;
    let kind = py.text("write")?;
    let principal = class.call(
        &[],
        &[
            ("role", &py.text("system")?),
            ("name", &py.text("merge-close")?),
        ],
    )?;
    let request = |watch: bool, apply: bool| -> Result<std::result::Result<Value, String>> {
        let body = py.json(&json!({"apply":apply, "watch":watch}))?;
        let lock = server.attr("lock")?;
        let timer = timing
            .attr("RequestTimer")?
            .call(&[&lock, &kind], &[("verb", &verb)])?;
        timer.method("__enter__", &[])?;
        let reply =
            dispatch.call_preserving_error(&[&handler, &verb, &body, &principal], || {
                timer.method("__exit__", &[&none, &none, &none])?;
                Ok(())
            })?;
        match reply {
            Some(reply) => Ok(Ok(reply.decode_json()?)),
            None => Ok(Err(py.exception_summary()?)),
        }
    };

    // Probe inside the close report itself, before the later watched-alert write.
    assert!(request(false, false)?.unwrap()["alert"].is_null());
    assert_eq!(watcher.attr("call_count")?.decode_json::<usize>()?, 0);
    for _ in 0..2 {
        output.method("reset_mock", &[])?;
        assert_eq!(request(true, false)?.unwrap()["alert"], false);
        assert!(!lock.method("locked", &[])?.truth()?);
        assert_eq!(output.attr("call_count")?.decode_json::<usize>()?, 1);
        let call = output.attr("call_args")?;
        let line = py.decode(&call.attr("args")?.tuple_at(0)?)?;
        assert!(
            line.starts_with("keeper: request_timing ") && line.contains("verb=close_merged_auto"),
            "{line}"
        );
        let field = |name| {
            line.split_whitespace()
                .find_map(|field| field.strip_prefix(name))
        };
        let hold = field("hold_ms=").and_then(|value| value.parse::<u64>().ok());
        assert!(hold.is_some_and(|ms| ms < 2_000), "{line}");
        if cfg!(target_os = "linux") {
            assert!(
                field("rss_delta_kib=")
                    .and_then(|value| value.parse::<i64>().ok())
                    .is_some(),
                "{line}"
            );
        }
    }
    assert_eq!(close.attr("call_count")?.decode_json::<usize>()?, 3);
    assert_eq!(watcher.attr("call_count")?.decode_json::<usize>()?, 2);
    assert_eq!(refresh.attr("_bundle")?.value, none.value);
    assert_eq!(view.attr("_warmed")?.value, index.value);

    view.set("replace_index", &builtins.attr("True")?)?;
    assert_eq!(
        request(true, false)?.unwrap_err(),
        "conflict: merge index changed during the watched preview"
    );
    store.set("_warmed", &index)?;
    view.set("replace_index", &builtins.attr("False")?)?;

    let error = py.module("plangraph.keeper.errors")?.method(
        "Refused",
        &[&py.text("conflict")?, &py.text("fixture scan refused")?],
    )?;
    close.set("side_effect", &error)?;
    assert_eq!(
        request(false, false)?.unwrap_err(),
        "conflict: fixture scan refused"
    );
    close.set("side_effect", &probe)?;
    assert_eq!(
        reader_context
            .attr("__exit__")?
            .attr("call_count")?
            .decode_json::<usize>()?,
        5
    );
    assert_eq!(watcher.attr("call_count")?.decode_json::<usize>()?, 2);

    reader_context
        .attr("__enter__")?
        .set("side_effect", &builtins.attr("RuntimeError")?)?;
    assert_eq!(
        request(false, false)?.unwrap_err(),
        "unavailable: keeper read connection unavailable"
    );
    store.set("_auto_close_one", &py.select_page(&none)?)?;
    assert_eq!(
        request(false, true)?.unwrap_err(),
        "unavailable: keeper read connection unavailable"
    );
    reader_context
        .attr("__enter__")?
        .set("side_effect", &none)?;
    assert!(request(false, false)?.is_ok());

    // Exercise the successful applying POST against the same committed-reader route.
    let writer_lock = timing.method("KeeperLock", &[])?;
    server.set("lock", &writer_lock)?;
    view.set("conn", &py.dict()?)?;
    view.set("expected_index", &index)?;
    super::frozen_apply_tests::configure_reader(py, &view, &store, &writer_lock, &"a".repeat(40))?;
    let response = request(false, true)?.unwrap();
    assert_eq!(response["closed"][0]["key"], "demo:NEW");
    assert!(!writer_lock.method("_is_owned", &[])?.truth()?);
    Ok(())
}

/// Try to acquire the lock from the actual report body and check its pinned index.
unsafe extern "C" fn report(payload: Raw, args: Raw, _: Raw) -> Raw {
    invoke(payload, args, |py, payload, _| {
        let view = payload.tuple_at(0)?;
        let index = payload.tuple_at(1)?;
        let lock = payload.tuple_at(2)?;
        let builtins = py.module("builtins")?;
        let no = builtins.attr("False")?;
        if view.attr("_warmed")?.value != index.value || !lock.method("acquire", &[&no])?.truth()? {
            return Err("dry-run report held the writer lock or lost its published index".into());
        }
        lock.method("release", &[])?;
        if builtins
            .method("getattr", &[&view, &py.text("replace_index")?, &no])?
            .truth()?
        {
            payload.tuple_at(4)?.set("_warmed", &py.dict()?)?;
        }
        payload.tuple_at(3).map(Some)
    })
}

/// Only the in-memory report excludes the lock. The watcher alert is a write.
unsafe extern "C" fn alert(lock: Raw, args: Raw) -> Raw {
    invoke(lock, args, |py, lock, _| {
        if !lock.method("locked", &[])?.truth()? {
            return Err("watcher alert executed outside the writer lock".into());
        }
        py.module("builtins")?.attr("False").map(Some)
    })
}
