//! Compare the original and native replies and database journals as serialized bytes.
use super::{
    behavior::{cancel, edit, priority, Case},
    fixture, install, postgres,
};
use pyo3::{
    prelude::*,
    types::{PyDict, PyList, PyTuple},
};
use serde_json::{json, Value};

const BASELINE: &str = "PG_BATCH_GRAPH_BASELINE";
const RECORD: &str = "BATCH_PARITY_RECORD=";

/// All accepted and refused fixture cases preserve their original wire and journal data.
pub(crate) fn answers_equal_the_recorded_ones() {
    compare("answers_equal_the_recorded_ones", |py, _| record(py));
}

/// Match the unhooked batch's committed dependency rows and preserve retained pairs.
pub(crate) fn dependency_edits_match_original_and_write_only_changed_pairs() {
    compare(
        "dependency_edits_match_original_and_write_only_changed_pairs",
        dependency_record,
    );
}

fn compare(name: &str, record: fn(Python<'_>, bool) -> PyResult<String>) {
    if std::env::var_os(super::CHILD).is_some() {
        postgres(module_path!(), name, |py| {
            let baseline = std::env::var_os(BASELINE).is_some();
            install_for_parity(py, baseline).unwrap();
            println!("{RECORD}{}", record(py, baseline).unwrap());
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
    let after = parity_record(&after);
    assert_eq!(after, before);
}

fn dependency_record(py: Python<'_>, baseline: bool) -> PyResult<String> {
    let case = Case::new(py)?;
    case.raw.call_method1("execute", (
        "INSERT INTO edges(src,dst) VALUES ('demo:K0002','demo:K0006'),('demo:K0002','demo:K0007')",
    ))?;
    let raw = case.raw.getattr("_raw")?;
    for sql in [
        "CREATE TABLE edge_writes (verb text, src text, dst text)",
        "CREATE FUNCTION record_edge_write() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
           IF TG_OP = 'DELETE' THEN
             INSERT INTO edge_writes VALUES (TG_OP, OLD.src, OLD.dst);
           ELSE
             INSERT INTO edge_writes VALUES (TG_OP, NEW.src, NEW.dst);
           END IF;
           RETURN NULL;
         END;
         $$",
        "CREATE TRIGGER record_edge_write AFTER INSERT OR UPDATE OR DELETE ON edges
         FOR EACH ROW EXECUTE FUNCTION record_edge_write()",
    ] {
        raw.call_method1("execute", (sql,))?;
    }
    let reply = case.apply(
        json!([
            {"op":"add_dep", "key":"demo:K0002", "dep":"K0008"},
            {"op":"remove_dep", "key":"demo:K0002", "dep":"K0007"},
            {"op":"edit", "key":"demo:K0002",
             "fields":{"depends_on":["K0004","K0008","K0009"],"fixes":"K0005"}}
        ]),
        false,
    )?;
    assert_eq!(reply.get_item("applied")?.extract::<usize>()?, 3);
    let reader = case.connect()?;
    let edges = triples(&reader, "SELECT src,dst,rel FROM edges ORDER BY src,dst")?;
    let fixes: String = reader
        .call_method1(
            "execute",
            ("SELECT fixes FROM items WHERE key='demo:K0002'",),
        )?
        .call_method0("fetchone")?
        .get_item(0)?
        .extract()?;
    assert_eq!(fixes, "demo:K0005");
    if !baseline {
        let writes = triples(
            &reader,
            "SELECT verb,src,dst FROM edge_writes ORDER BY verb,src,dst",
        )?;
        assert_eq!(
            writes,
            [
                (
                    "DELETE".to_owned(),
                    "demo:K0002".to_owned(),
                    "demo:K0006".to_owned()
                ),
                (
                    "DELETE".to_owned(),
                    "demo:K0002".to_owned(),
                    "demo:K0007".to_owned()
                ),
                (
                    "INSERT".to_owned(),
                    "demo:K0002".to_owned(),
                    "demo:K0008".to_owned()
                ),
                (
                    "INSERT".to_owned(),
                    "demo:K0002".to_owned(),
                    "demo:K0009".to_owned()
                ),
            ]
        );
    }
    reader.call_method0("close")?;
    Ok(json!(edges).to_string())
}

fn triples(conn: &Bound<'_, PyAny>, sql: &str) -> PyResult<Vec<(String, String, String)>> {
    conn.call_method1("execute", (sql,))?
        .try_iter()?
        .map(|row| {
            let row = row?;
            Ok((
                row.get_item(0)?.extract()?,
                row.get_item(1)?.extract()?,
                row.get_item(2)?.extract()?,
            ))
        })
        .collect()
}

/// Start through the same daemon entry while skipping only the batch graph in the baseline.
fn install_for_parity(py: Python<'_>, baseline: bool) -> PyResult<()> {
    if baseline {
        let store = py.import("plangraph.keeper.store")?.getattr("Store")?;
        let options = PyDict::new(py);
        options.set_item("create", true)?;
        let patch = py.import("unittest.mock")?.getattr("patch")?.call_method(
            "object",
            (&store, "_native_batch_graph_installed", true),
            Some(&options),
        )?;
        super::in_context(&patch, || install(py))
    } else {
        install(py)
    }
}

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
        "SELECT * FROM events ORDER BY seq",
        "SELECT * FROM oversight_ops ORDER BY id",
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
