//! Compare the original and native replies and database journals as serialized bytes.
use super::{
    behavior::{cancel, edit, priority, Case},
    fixture, http, install, postgres,
};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyList, PyTuple},
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const BASELINE: &str = "PG_BATCH_PARITY_BASELINE";
const RECORD: &str = "batch parity record: ";

/// Count real validator calls below the native reuse layer.
pub(crate) fn final_validation_reuses_prepared_and_final_findings() {
    postgres(
        module_path!(),
        "final_validation_reuses_prepared_and_final_findings",
        |py| check_validation_reuse(py).unwrap(),
    );
}

/// Count prefetch and final-validation calls in separate phases.
fn check_validation_reuse(py: Python<'_>) -> PyResult<()> {
    let views = py.import("plangraph.views")?;
    let validate = views.getattr("validate")?.unbind();
    let calls = Arc::new(Mutex::new((false, 0usize, 0usize)));
    let observed = Arc::clone(&calls);
    let count = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        {
            let mut observed = observed.lock().unwrap();
            if observed.0 {
                observed.2 += 1;
            } else {
                observed.1 += 1;
            }
        }
        validate
            .bind(args.py())
            .call(args, kwargs)
            .map(Bound::unbind)
    })?;
    views.setattr("validate", count)?;
    install(py)?;
    for (ops, expected) in [(json!([priority()]), 0), (json!([cancel(), edit()]), 1)] {
        let case = Case::new(py)?;
        let final_validation = case.store.getattr("_final_validation")?.unbind();
        let observed = Arc::clone(&calls);
        let final_check = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            observed.lock().unwrap().0 = true;
            let result = final_validation.bind(args.py()).call(args, kwargs);
            observed.lock().unwrap().0 = false;
            result.map(Bound::unbind)
        })?;
        case.store.setattr("_final_validation", final_check)?;
        *calls.lock().unwrap() = (false, 0, 0);
        let count = ops.as_array().unwrap().len();
        let reply = http::apply(
            &case.database,
            &case.store,
            case.router.clone(),
            json!({"ops":ops}),
        )?;
        assert_eq!(reply.get_item("applied")?.extract::<usize>()?, count);
        let (_, outside, inside) = *calls.lock().unwrap();
        assert_eq!(outside, 1, "prepare the before findings once");
        assert_eq!(
            inside, expected,
            "whole validator calls during final validation"
        );
    }
    Ok(())
}

/// A replacement must leave the retained pair physically untouched.
pub(crate) fn replacing_dependencies_only_writes_changed_pairs() {
    postgres(
        module_path!(),
        "replacing_dependencies_only_writes_changed_pairs",
        |py| check_changed_pairs(py).unwrap(),
    );
}

/// Record each physical edge write on the writer's session.
fn check_changed_pairs(py: Python<'_>) -> PyResult<()> {
    install(py)?;
    let case = Case::new(py)?;
    case.raw.call_method1("execute", (
            "INSERT INTO edges(src,dst) VALUES ('demo:K0002','demo:K0006'),('demo:K0002','demo:K0007')",
        ))?;
    // The fixture owns the schema and can install DDL using its admin connection.
    let admin = case.raw.getattr("_raw")?;
    for sql in [
        "CREATE TEMP TABLE edge_writes (verb TEXT, target TEXT)",
        "CREATE FUNCTION record_edge_write() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN
                 IF TG_OP = 'DELETE' THEN
                     INSERT INTO pg_temp.edge_writes VALUES ('delete', OLD.dst);
                 ELSE
                     INSERT INTO pg_temp.edge_writes VALUES (lower(TG_OP), NEW.dst);
                 END IF;
                 RETURN NULL;
             END; $$",
        "CREATE TRIGGER record_edge_delete AFTER DELETE ON edges
             FOR EACH ROW WHEN (OLD.src='demo:K0002') EXECUTE FUNCTION record_edge_write()",
        "CREATE TRIGGER record_edge_insert AFTER INSERT ON edges
             FOR EACH ROW WHEN (NEW.src='demo:K0002') EXECUTE FUNCTION record_edge_write()",
        "CREATE TRIGGER record_edge_update AFTER UPDATE ON edges
             FOR EACH ROW WHEN (OLD.src='demo:K0002' OR NEW.src='demo:K0002') EXECUTE FUNCTION record_edge_write()",
    ] {
        admin.call_method1("execute", (sql,))?;
    }
    let reply = case.apply(
        json!([{"op":"edit","key":"demo:K0002","fields":{"depends_on":["K0004","K0006","K0008"]}}]),
        false,
    )?;
    assert_eq!(reply.get_item("applied")?.extract::<usize>()?, 1);
    let writes = case.raw.call_method1(
        "execute",
        ("SELECT verb,target FROM edge_writes ORDER BY verb,target",),
    )?;
    let writes = writes
        .try_iter()?
        .map(|row| {
            let row = row?;
            Ok((
                row.get_item(0)?.extract::<String>()?,
                row.get_item(1)?.extract::<String>()?,
            ))
        })
        .collect::<PyResult<Vec<_>>>()?;
    assert_eq!(
        writes,
        [
            ("delete".into(), "demo:K0007".into()),
            ("insert".into(), "demo:K0008".into()),
        ]
    );
    Ok(())
}

/// All accepted and refused fixture cases preserve their original wire and journal data.
pub(crate) fn answers_equal_the_recorded_ones() {
    let name = "answers_equal_the_recorded_ones";
    if std::env::var_os(super::CHILD).is_some() {
        postgres(module_path!(), name, |py| {
            install_for_parity(py, std::env::var_os(BASELINE).is_some()).unwrap();
            println!("{RECORD}{}", record(py).unwrap());
        });
        return;
    }
    let before = super::postgres_child(module_path!(), name, |child| {
        child.env(BASELINE, "1");
    });
    let after = super::postgres_child(module_path!(), name, |child| {
        child.env_remove(BASELINE);
    });
    let before = parity_record(&before);
    assert!(
        before.contains(r#""spec_notices":"#),
        "baseline lacks spec notices"
    );
    assert_eq!(parity_record(&after), before);
}

/// Start through the same daemon entry while skipping only the batch graph in the baseline.
fn install_for_parity(py: Python<'_>, baseline: bool) -> PyResult<()> {
    let store = py.import("plangraph.keeper.store")?.getattr("Store")?;
    let marker = "_native_batch_graph_installed";
    assert!(!store.hasattr(marker)?);
    if baseline {
        let options = PyDict::new(py);
        options.set_item("create", true)?;
        let patch = py.import("unittest.mock")?.getattr("patch")?.call_method(
            "object",
            (&store, marker, true),
            Some(&options),
        )?;
        super::in_context(&patch, || install(py))?;
    } else {
        install(py)?;
    }
    assert_eq!(store.hasattr(marker)?, !baseline);
    Ok(())
}

/// Extract the serialized record from one isolated trial.
fn parity_record(output: &str) -> &str {
    output
        .lines()
        .find_map(|line| line.strip_prefix(RECORD))
        .expect("parity child returned its replies and journal")
}

/// Record the same route outcomes for router, a granted lead and oversight.
fn record(py: Python<'_>) -> PyResult<String> {
    let case = Case::new(py)?;
    let options = PyDict::new(py);
    let results = PyList::empty(py);
    options.set_item("dry_run", true)?;
    results.append(reply(
        &case,
        &case.router,
        json!([priority(), edit()]),
        &options,
    )?)?;
    options.clear();
    let mut missing = cancel();
    missing["key"] = json!("demo:MISSING");
    let mut second = cancel();
    second["key"] = json!("demo:MISSING2");
    results.append(reply(
        &case,
        &case.router,
        json!([cancel(), missing, second]),
        &options,
    )?)?;
    results.append(reply(
        &case,
        &case.router,
        json!([cancel(), edit(), priority()]),
        &options,
    )?)?;
    let auth = py.import("plangraph.keeper.auth")?;
    let token = auth.call_method1("add_principal", (&case.raw, "lead", "l1", ["demo"]))?;
    let lead = auth.call_method1("authenticate", (&case.raw, token))?;
    case.store
        .call_method1("grant_apply", (&case.router, "lead", "demo"))?;
    let mut lead_op = priority();
    lead_op["key"] = json!("demo:K0002");
    results.append(reply(&case, &lead, json!([priority(), lead_op]), &options)?)?;
    let patch_options = PyDict::new(py);
    patch_options.set_item("return_value", "fixture-token")?;
    let patch = py.import("unittest.mock")?.call_method(
        "patch",
        ("plangraph.keeper.store_oversight.secrets.token_urlsafe",),
        Some(&patch_options),
    )?;
    let oversight = super::in_context(&patch, || {
        fixture::oversight(&case.raw, &case.store, &case.router)
    })?;
    let oversight_op = json!({
        "op":"priority", "key":"demo:K0002", "priority":5,
        "reason":"Fixture priority", "finding":"fixture-1"
    });
    options.set_item("batch_ref", "fixture")?;
    options.set_item("dry_run", true)?;
    results.append(reply(&case, &oversight, json!([oversight_op]), &options)?)?;
    options.del_item("dry_run")?;
    results.append(reply(&case, &oversight, json!([oversight_op]), &options)?)?;
    let mut refused = cancel();
    refused["reason"] = json!("Fixture refusal");
    refused["finding"] = json!("fixture-2");
    results.append(reply(&case, &oversight, json!([refused]), &options)?)?;
    for sql in [
        "UPDATE items SET fixes='demo:K0005' WHERE key IN ('demo:K0008','demo:K0009')",
        "INSERT INTO edges(src,dst) VALUES ('demo:K0002','demo:K0006'),('demo:K0002','demo:K0007')",
    ] {
        case.raw.call_method1("execute", (sql,))?;
    }
    results.append(reply(
        &case,
        &case.router,
        json!([{"op":"edit","key":"demo:K0002","fields":{"fixes":"K0005"}}, priority()]),
        &options,
    )?)?;
    results.append(reply(
        &case,
        &case.router,
        json!([{"op":"edit","key":"demo:K0002","fields":{"depends_on":["K0006","K0008"]}}]),
        &options,
    )?)?;
    for sql in [
        "SELECT * FROM events ORDER BY seq",
        "SELECT * FROM oversight_ops ORDER BY id",
        "SELECT * FROM edges ORDER BY src,dst",
    ] {
        let rows = PyList::empty(py);
        for row in case.raw.call_method1("execute", (sql,))?.try_iter()? {
            rows.append(py.get_type::<PyList>().call1((row?,))?)?;
        }
        results.append(rows)?;
    }
    let formats = PyDict::new(py);
    formats.set_item("ensure_ascii", false)?;
    formats.set_item("separators", (",", ":"))?;
    py.import("json")?
        .call_method("dumps", (results,), Some(&formats))?
        .extract()
}

/// Capture the original refusal code and message as part of the parity record.
fn reply<'py>(
    case: &Case<'py>,
    principal: &Bound<'py, PyAny>,
    ops: Value,
    options: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = case.store.py();
    let ops = fixture::payload(py, ops)?;
    match case
        .store
        .call_method("apply_ops", (principal, ops), Some(options))
    {
        Err(error)
            if error
                .value(py)
                .is_instance(&py.import("plangraph.keeper.errors")?.getattr("Refused")?)? =>
        {
            let refusal = error.value(py);
            PyTuple::new(py, [refusal.getattr("code")?, refusal.getattr("msg")?])
                .map(Bound::into_any)
        }
        reply => reply,
    }
}
