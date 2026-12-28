//! Request-local probes for the Keeper read fixtures.
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyTuple},
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
#[derive(Default)]
pub(super) struct Samples {
    pub phases: BTreeMap<&'static str, Duration>,
    pub phase_statements: BTreeMap<&'static str, usize>,
    pub queries: Vec<String>,
    pub statements: Vec<Statement>,
    pub dispatch: Option<Duration>,
    pub dispatch_statements: usize,
    pub explain: bool,
    pub server_jit: bool,
}

pub(super) struct Statement {
    pub sql: String,
    pub elapsed: Duration,
    pub plan: Option<Value>,
}

pub(super) type Trace = Arc<Mutex<Samples>>;
pub(super) const EXPLAIN: &str = "EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)";

thread_local! {
    static REQUEST_START: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Time Python seams within the request and count its SQL statements.
fn watch(
    owner: &Bound<'_, PyAny>,
    method: &str,
    phase: &'static str,
    descriptor: bool,
    trace: &Trace,
) -> PyResult<()> {
    let py = owner.py();
    let original = owner.getattr(method)?.unbind();
    let trace = Arc::clone(trace);
    let wrap = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let request_start = REQUEST_START.get();
        let started = Instant::now();
        if phase != "request" && request_start.is_none() {
            return original
                .bind(args.py())
                .call(args, kwargs)
                .map(Bound::unbind);
        }
        let before = trace.lock().unwrap().statements.len();
        if phase == "request" {
            REQUEST_START.set(Some(started));
        } else if phase == "dispatch" {
            let mut samples = trace.lock().unwrap();
            samples.dispatch = request_start.map(|start| started - start);
            samples.dispatch_statements = before;
        }
        let query = if phase == "queries" {
            Some(args.get_item(1)?.extract::<String>()?)
        } else {
            None
        };
        let result = original.bind(args.py()).call(args, kwargs);
        if phase == "request" {
            REQUEST_START.set(None);
        }
        let mut samples = trace.lock().unwrap();
        *samples.phases.entry(phase).or_default() += started.elapsed();
        let statements = samples.statements.len() - before;
        *samples.phase_statements.entry(phase).or_default() += statements;
        if let Some(query) = query {
            samples.queries.push(query);
        }
        result.map(Bound::unbind)
    })?;
    if descriptor {
        let bound = py
            .import("functools")?
            .call_method1("partialmethod", (wrap,))?;
        owner.setattr(method, bound)
    } else {
        owner.setattr(method, wrap)
    }
}

/// Trace the cursor used by both connection control and application queries.
/// Run plans on a separate diagnostic request to keep them out of the samples.
pub(super) fn observe_statements(trace: &Trace) {
    let trace = Arc::clone(trace);
    Python::attach(|py| -> PyResult<()> {
        let cursor = py.import("psycopg")?.getattr("Cursor")?;
        let original = cursor.getattr("execute")?.unbind();
        let wrap = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            let py = args.py();
            let original = original.bind(py);
            if REQUEST_START.get().is_none() {
                return original.call(args, kwargs).map(Bound::unbind);
            }
            let query = args.get_item(1)?;
            let mut sql = query
                .extract::<String>()
                .or_else(|_| query.call_method0("as_string")?.extract())?;
            let (server_jit, explain) = {
                let samples = trace.lock().unwrap();
                (samples.server_jit, samples.explain)
            };
            // Compare the server default in the existing setup round trip.
            let call_args = match sql
                .strip_suffix("; SET jit = off")
                .filter(|prefix| server_jit && prefix.starts_with("SET lock_timeout = "))
            {
                Some(prefix) => {
                    sql = format!("{prefix}; SET jit TO DEFAULT");
                    let mut values =
                        vec![args.get_item(0)?, sql.clone().into_pyobject(py)?.into_any()];
                    values.extend(args.iter().skip(2));
                    PyTuple::new(py, values)?
                }
                None => args.clone(),
            };
            let query = sql.trim_start();
            let explainable = (query.starts_with("SELECT") || query.starts_with("WITH"))
                && !query.contains("pg_advisory_");
            let plan =
                if explain && explainable {
                    let explain = format!("{EXPLAIN} {query}");
                    let mut values = vec![args.get_item(0)?, explain.into_pyobject(py)?.into_any()];
                    values.extend(args.iter().skip(2));
                    let plan = original
                        .call(PyTuple::new(py, values)?, kwargs)?
                        .call_method0("fetchone")?
                        .get_item(0)?;
                    let encoded: String = py
                        .import("json")?
                        .call_method1("dumps", (plan,))?
                        .extract()?;
                    Some(serde_json::from_str(&encoded).map_err(|error| {
                        pyo3::exceptions::PyValueError::new_err(error.to_string())
                    })?)
                } else {
                    None
                };
            let started = Instant::now();
            let result = original.call(call_args, kwargs);
            trace.lock().unwrap().statements.push(Statement {
                sql,
                elapsed: started.elapsed(),
                plan,
            });
            result.map(Bound::unbind)
        })?;
        let descriptor = py
            .import("functools")?
            .call_method1("partialmethod", (wrap,))?;
        cursor.setattr("execute", descriptor)
    })
    .unwrap();
}

/// Install the phase probes in this fixture's isolated interpreter.
pub(super) fn observe() -> Trace {
    let trace = Trace::default();
    Python::attach(|py| -> PyResult<()> {
        let handler = py
            .import("plangraph.keeper.api")?
            .getattr("KeeperHandler")?;
        watch(&handler, "_request", "request", true, &trace)?;
        let postgres = py.import("plangraph.keeper.db_pg")?;
        watch(postgres.as_any(), "_connect", "connection", false, &trace)?;
        watch(
            &postgres.getattr("PgConnection")?,
            "execute",
            "queries",
            true,
            &trace,
        )?;
        let auth = py.import("plangraph.keeper.auth")?;
        watch(
            auth.as_any(),
            "authenticate",
            "authentication",
            false,
            &trace,
        )?;
        let store = py.import("plangraph.keeper.store")?.getattr("Store")?;
        watch(
            &py.import("plangraph.keeper.api")?
                .getattr("KeeperHTTPServer")?,
            "_apply_read_audits",
            "audit_write",
            true,
            &trace,
        )?;
        for (name, phase) in [
            ("ready", "dispatch"),
            ("ready_data", "dispatch"),
            ("_check_principal", "authentication"),
            ("_all_items", "graph_load"),
            ("_item", "key_load"),
            ("_ready_items", "compute"),
            ("_task_context", "context"),
            ("_work", "git_work"),
            ("_show", "compute"),
            ("_brief", "compute"),
        ] {
            watch(&store, name, phase, true, &trace)?;
        }
        let fmt = py.import("plangraph.keeper.fmt")?;
        for name in ["ready_text", "show_text"] {
            watch(fmt.as_any(), name, "text", false, &trace)?;
        }
        let brief = py.import("plangraph.keeper.brief")?;
        watch(brief.as_any(), "show", "dispatch", false, &trace)?;
        watch(brief.as_any(), "brief_text", "text", false, &trace)?;
        Ok(())
    })
    .unwrap();
    trace
}
