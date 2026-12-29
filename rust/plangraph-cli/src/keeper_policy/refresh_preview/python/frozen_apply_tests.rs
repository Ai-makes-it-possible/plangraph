//! Exercise native scoped apply with the actual Store close and transaction bodies.
use super::{
    batch::{invoke, method},
    MethodCall, MethodDef, Object, Python, Raw, Result,
};
use serde_json::json;
mod evidence;

static PAGE: MethodDef = MethodDef {
    name: c"test_native_frozen_page".as_ptr(),
    call: MethodCall { keywords: page },
    flags: 0x0001 | 0x0002,
    doc: std::ptr::null(),
};
static ROW: MethodDef = method(c"test_native_current_row", current_row);
static PREPARE: MethodDef = method(c"test_native_prepare_proof", prepare);
static WRITE: MethodDef = MethodDef {
    name: c"test_native_close_write".as_ptr(),
    call: MethodCall {
        keywords: check_lock,
    },
    flags: 0x0001 | 0x0002,
    doc: std::ptr::null(),
};
static SEATS: MethodDef = method(c"test_native_close_seats", seats);
/// Install the real close policy on the reader with controlled SQL and evidence adapters.
pub(in super::super) fn configure<'py>(
    py: &'py Python,
    namespace: &Object<'py>,
    tip: &str,
) -> Result<()> {
    let get = |name| namespace.method("__getitem__", &[&py.text(name)?]);
    let (reader, store, lock) = (get("reader")?, get("store")?, get("lock")?);
    configure_reader(py, &reader, &store, &lock, tip)
}

pub(super) fn configure_reader<'py>(
    py: &'py Python,
    reader: &Object<'py>,
    store: &Object<'py>,
    lock: &Object<'py>,
    tip: &str,
) -> Result<()> {
    let reader_conn = reader.attr("conn")?;
    let mock = py.module("unittest.mock")?.attr("Mock")?;
    let constant = |value: &Object<'py>| py.select_page(value);
    let writer_conn = mock.call(&[], &[])?;
    let builtins = py.module("builtins")?;
    let none = builtins.attr("None")?;
    let no = builtins.attr("False")?;
    let yes = builtins.attr("True")?;
    let zero = py.int(0)?;
    writer_conn.set("lost", &no)?;
    for (name, value) in [
        ("conn", writer_conn.owned()),
        ("_audit", constant(&none)?),
        ("_writing", zero.owned()),
        ("_check_principal", constant(&none)?),
        ("_note_merged_parts", constant(&none)?),
    ] {
        store.set(name, &value)?;
    }
    let store_class = py.module("plangraph.keeper.store")?.attr("Store")?;
    reader.set("AUTO_STATES", &store_class.attr("AUTO_STATES")?)?;
    reader.set("_CLOSE_PINS", &store_class.attr("_CLOSE_PINS")?)?;
    reader.set("_audit", &constant(&none)?)?;
    reader.set("_check_principal", &constant(&none)?)?;
    reader.set("_batch", &none)?;
    reader.set("_read_gen", &py.int(7)?)?;
    reader.set("_item_cache", &mock.call(&[], &[])?)?;
    let row = py.json(&json!({
        "key":"demo:NEW", "state":"in_review", "epoch":1, "kind":"lane",
        "project":"demo", "review_tier":"standard",
    }))?;
    let rows = py.dict()?;
    rows.method("__setitem__", &[&py.text("demo:NEW")?, &row])?;
    reader.set("_item", &rows.attr("get")?)?;
    let changed = row.method("copy", &[])?;
    changed.method("__setitem__", &[&py.text("epoch")?, &py.int(2)?])?;
    let facts = py.arguments(&[reader, &reader_conn, &row, &changed])?;
    let current = py.scoped_callable(&ROW, &facts)?;
    reader.set("_get_or_refuse", &current)?;
    store.set("_get_or_refuse", &current)?;
    let partial = py.module("functools")?.attr("partial")?;
    for name in ["_write", "_deploy_pending_result", "_auto_close_one"] {
        reader.set(
            name,
            &partial.call(&[&store_class.attr(name)?, reader], &[])?,
        )?;
    }
    store.set("_auto_close_one", &reader.attr("_auto_close_one")?)?;
    let proof =
        py.json(&json!([{"merge_sha":tip, "head":tip,"merged_at":"2026-12-21T09:00:00Z"}]))?;
    let git = mock.call(&[], &[])?;
    let empty_listing = py.module("types")?.method("SimpleNamespace", &[])?;
    empty_listing.set("stdout", &py.text("")?)?;
    empty_listing.set("returncode", &zero)?;
    git.set("_run", &constant(&empty_listing)?)?;
    let prepare = py.scoped_callable(&PREPARE, &py.arguments(&[lock, &proof, &git])?)?;
    let write = py.scoped_callable(&WRITE, &py.arguments(&[lock, reader, &writer_conn])?)?;
    let cited = py.scoped_callable(&PREPARE, &py.arguments(&[lock, &py.dict()?, &none])?)?;
    reader.set("_auto_seats", &py.scoped_callable(&SEATS, reader)?)?;
    for (name, value) in [
        ("_adapter", constant(&none)?),
        ("_lane_merge_decision", constant(&none)?),
        ("_merged_auto_proofs", prepare),
        ("_merge_project", constant(&py.text("demo")?)?),
        ("_merged_cited_parts", cited),
        (
            "_auto_deploy_scan",
            constant(&py.json(&json!([[tip, [], []], []]))?)?,
        ),
        ("_deploy_pending", constant(&py.json(&json!([]))?)?),
        (
            "_landing_floor",
            mock.call(&[], &[("return_value", &none)])?,
        ),
        ("_live_status", constant(&none)?),
        ("_flags_of", constant(&py.dict()?)?),
        ("_assert_unlocked", constant(&none)?),
        ("_card_requires_non_anthropic_seats", constant(&no)?),
        (
            "_landing_evidence",
            constant(&py.json(&json!({"flags":{}}))?)?,
        ),
        ("_land_merged", write),
        ("_deploy_scan_current", constant(&yes)?),
    ] {
        reader.set(name, &value)?;
    }
    let apply = py.scoped_callable(
        &PAGE,
        &py.arguments(&[reader, &reader_conn, &writer_conn, lock, &row])?,
    )?;
    reader.set("close_merged_auto", &apply)
}

pub(in super::super) fn exercise_error_reports<'py>(
    py: &'py Python,
    namespace: &Object<'py>,
    pass: impl Fn() -> serde_json::Value,
) -> Result<()> {
    let reader = namespace.method("__getitem__", &[&py.text("reader")?])?;
    let errors = py.module("plangraph.keeper.errors")?;
    let mock = py.module("unittest.mock")?.attr("Mock")?;
    for (error, reason) in [
        (
            errors.method("ConnectionLost", &[&py.text("commit")?])?,
            "ConnectionLost: commit",
        ),
        (
            errors.method(
                "Refused",
                &[&py.text("conflict")?, &py.text("fixture refusal")?],
            )?,
            "conflict: fixture refusal",
        ),
        (
            py.module("builtins")?.method(
                "OSError",
                &[&py.text("host=fixture.invalid dbname=fixture path=/example/private/keeper")?],
            )?,
            "OSError",
        ),
    ] {
        reader.set(
            "close_merged_auto",
            &mock.call(&[], &[("side_effect", &error)])?,
        )?;
        let report = pass();
        assert_eq!(report["scan"], "failed", "{report}");
        assert_eq!(
            report["reason"],
            format!("keeper committed merge close failed: {reason}")
        );
        // The page was entered, so the pass must not claim that nothing was applied.
        assert_eq!(report["phase"], "apply", "{report}");
        assert_eq!(report["apply_started"], true, "{report}");
    }
    Ok(())
}

/// Drive stale pending, stale close, and a fresh close in the daemon's committed apply page.
unsafe extern "C" fn page(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(payload, args, |py, data, args| {
        let result = (|| {
            let (view, reader, writer, lock, item) = (
                data.tuple_at(0)?,
                data.tuple_at(1)?,
                data.tuple_at(2)?,
                data.tuple_at(3)?,
                data.tuple_at(4)?,
            );
            let builtins = py.module("builtins")?;
            let yes = builtins.attr("True")?;
            let no = builtins.attr("False")?;
            let wanted = view.attr_or_none("expected_index")?;
            let index = view.attr("_warmed")?;
            if lock.method("_is_owned", &[])?.truth()?
                || !index.truth()?
                || (wanted.truth()? && wanted.value != index.value)
            {
                return Err(
                    "applying page selection held the writer lock or lost its index".into(),
                );
            }
            if kwargs.is_null() {
                return Err("applying page did not receive frozen options".into());
            }
            unsafe { (py.0.incref)(kwargs) };
            let kwargs = py.object(kwargs, "apply options")?;
            for name in ["apply", "frozen"] {
                if kwargs.method("get", &[&py.text(name)?])?.value != yes.value {
                    return Err(format!("applying page omitted {name}=true"));
                }
            }
            let execute = writer.attr("execute")?;
            let candidate = view.attr("_auto_close_one")?;
            let principal = args.tuple_at(0)?;
            principal.set("name", &py.text("merge-close")?)?;
            let now = py.int(0)?;
            let invoke_candidate = || {
                candidate.call_preserving_error(&[&principal, &item, &no, &yes, &now], || Ok(()))
            };
            let project = view.attr("_merge_project")?;
            let refusal = py.module("plangraph.keeper.errors")?.method(
                "Refused",
                &[
                    &py.text("evidence_unverified")?,
                    &py.text("merge_repo_note_invalid")?,
                ],
            )?;
            let mock = py.module("unittest.mock")?.attr("Mock")?;
            view.set(
                "_merge_project",
                &mock.call(&[], &[("side_effect", &refusal)])?,
            )?;
            expect_refusal(
                py,
                invoke_candidate()?,
                "evidence_unverified: merge_repo_note_invalid",
            )?;
            view.set("_merge_project", &project)?;
            expect_sql(py, &execute, &[])?;

            view.set("stale", &yes)?;
            view.set(
                "_deploy_pending",
                &py.select_page(&py.json(&json!(["deployment_due"]))?)?,
            )?;
            expect_refusal(
                py,
                invoke_candidate()?,
                "conflict: item changed before recording a merge close alert",
            )?;
            expect_sql(py, &execute, &["BEGIN IMMEDIATE", "ROLLBACK"])?;
            expect_restored(&view, &reader, &lock)?;

            view.set("_deploy_pending", &py.select_page(&py.json(&json!([]))?)?)?;
            expect_refusal(
                py,
                invoke_candidate()?,
                "conflict: demo:NEW changed under the transaction",
            )?;
            expect_restored(&view, &reader, &lock)?;
            view.set("stale", &no)?;
            let Some(row) = invoke_candidate()? else {
                return Err(format!(
                    "fresh transaction refused: {}",
                    py.exception_summary()?
                ));
            };
            let row: serde_json::Value = row.decode_json()?;
            expect_restored(&view, &reader, &lock)?;
            expect_sql(
                py,
                &execute,
                &[
                    "BEGIN IMMEDIATE",
                    "ROLLBACK",
                    "BEGIN IMMEDIATE",
                    "ROLLBACK",
                    "BEGIN IMMEDIATE",
                    "COMMIT",
                ],
            )?;
            py.json(&json!({
                "closed":[row], "listed":[], "would_close":[], "parts":[], "deployment_pending":[],
            }))
            .map(Some)
        })();
        if let Err(error) = &result {
            eprintln!("scoped apply fixture: {error}");
        }
        result
    })
}

fn expect_restored(view: &Object<'_>, reader: &Object<'_>, lock: &Object<'_>) -> Result<()> {
    if view.attr("conn")?.value != reader.value
        || view.attr("_read_gen")?.decode_json::<i64>()? != 7
        || view
            .attr("__dict__")?
            .method("__contains__", &[&view.python.text("_writing")?])?
            .truth()?
        || lock.method("_is_owned", &[])?.truth()?
    {
        return Err("apply failed to restore the reader and release the writer lock".into());
    }
    Ok(())
}

fn expect_sql(py: &Python, execute: &Object<'_>, expected: &[&str]) -> Result<()> {
    let count = execute.attr("call_count")?.decode_json::<usize>()?;
    let calls = execute.attr("call_args_list")?;
    let commands = (0..count)
        .map(|position| {
            let call = calls.method("__getitem__", &[&py.int(position as _)?])?;
            py.decode(&call.attr("args")?.tuple_at(0)?)
        })
        .collect::<Result<Vec<_>>>()?;
    if commands != expected {
        return Err(format!(
            "expected writer SQL {expected:?}, got {commands:?}"
        ));
    }
    Ok(())
}

/// Return fixture diagnostics through the native callback without unwinding through Python.
fn expect_refusal(py: &Python, result: Option<Object<'_>>, expected: &str) -> Result<()> {
    if result.is_some() {
        return Err(format!(
            "expected {expected}, but applying returned success"
        ));
    }
    let error = py.exception_summary()?;
    if error != expected {
        return Err(format!("expected {expected}, got {error}"));
    }
    Ok(())
}

/// Model a new item epoch becoming visible on the writer between selection and apply.
unsafe extern "C" fn current_row(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |_, data, _| {
        let view = data.tuple_at(0)?;
        let is_writer = view.attr("conn")?.value != data.tuple_at(1)?.value;
        data.tuple_at(if is_writer && view.attr_or_none("stale")?.truth()? {
            3
        } else {
            2
        })?
        .method("copy", &[])
        .map(Some)
    })
}

/// A frozen proof read, including any attempted repeat, requires the lock to be free.
unsafe extern "C" fn prepare(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, data, _| {
        if data.tuple_at(0)?.method("_is_owned", &[])?.truth()? {
            return Err("merge proof read while writer was locked".into());
        }
        let git = data.tuple_at(2)?;
        let builtins = py.module("builtins")?;
        if git.value != builtins.attr("None")?.value {
            py.module("plangraph.keeper.context_sources")?.method(
                "_refs",
                &[&git, &py.text("fixture")?, &builtins.attr("True")?],
            )?;
        }
        data.tuple_at(1).map(Some)
    })
}

/// Exercise the immutable citation hook in both seat-check phases.
unsafe extern "C" fn seats(reader: Raw, args: Raw) -> Raw {
    invoke(reader, args, |py, reader, args| {
        let item = args.tuple_at(0)?;
        let proof = args.tuple_at(1)?.method("__getitem__", &[&py.int(0)?])?;
        let head = proof.method("__getitem__", &[&py.text("head")?])?;
        let heads = py
            .module("builtins")?
            .method("list", &[&py.arguments(&[&head])?])?;
        reader.method("_merged_cited_parts", &[&item, &heads])?;
        let witnesses = py.json(&json!([]))?;
        let none = py.module("builtins")?.attr("None")?;
        py.arguments(&[&witnesses, &none]).map(Some)
    })
}

/// The actual applying policy runs with the writer connection under its lock.
unsafe extern "C" fn check_lock(payload: Raw, args: Raw, _: Raw) -> Raw {
    invoke(payload, args, |py, data, _| {
        if !data.tuple_at(0)?.method("_is_owned", &[])?.truth()?
            || data.tuple_at(1)?.attr("conn")?.value != data.tuple_at(2)?.value
        {
            return Err("automatic close wrote without its writer transaction".into());
        }
        py.json(&json!({"state":"done"})).map(Some)
    })
}
