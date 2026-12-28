//! Request-local probes for the Keeper read fixtures.
use pyo3::{prelude::*, types::PyCFunction};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
#[derive(Default)]
pub(super) struct Samples {
    pub phases: BTreeMap<&'static str, Duration>,
    pub queries: Vec<String>,
    pub dispatch: Option<Duration>,
}

pub(super) type Trace = Arc<Mutex<Samples>>;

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
        if phase == "request" {
            REQUEST_START.set(Some(started));
        } else if phase == "dispatch" {
            trace.lock().unwrap().dispatch = request_start.map(|start| started - start);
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
        for (name, phase) in [
            ("ready", "dispatch"),
            ("ready_data", "dispatch"),
            ("_check_principal", "authentication"),
            ("_all_items", "graph_load"),
            ("_item", "key_load"),
            ("_ready_items", "compute"),
            ("_task_context", "context"),
            ("_show", "compute"),
            ("_brief", "compute"),
            ("_audit", "audit_write"),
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
