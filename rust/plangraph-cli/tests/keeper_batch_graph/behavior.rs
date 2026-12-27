//! Exercise batch transactions, isolated graph copies, and rollback.
use super::{fixture, install, postgres};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use serde_json::{json, Value};

pub(super) struct Case<'py> {
    pub(super) raw: Bound<'py, PyAny>,
    pub(super) counted: fixture::Counted<'py>,
    pub(super) store: Bound<'py, PyAny>,
    pub(super) router: Bound<'py, PyAny>,
    pub(super) database: fixture::Database<'py>,
}

impl<'py> Case<'py> {
    /// Open a fresh graph for each transaction or parity comparison.
    pub(super) fn new(py: Python<'py>) -> PyResult<Self> {
        let database = fixture::Database::new(py)?;
        let raw = database.conn.clone();
        let router = fixture::router(&raw)?;
        fixture::seed(&raw, 12, 2)?;
        let counted = fixture::Counted::observe(&raw, None, false)?;
        let store = fixture::store(&raw)?;
        Ok(Self {
            raw,
            counted,
            store,
            router,
            database,
        })
    }

    /// Run the real batch verb as the fixture's router.
    pub(super) fn apply(&self, ops: Value, dry_run: bool) -> PyResult<Bound<'py, PyAny>> {
        let py = self.store.py();
        let kwargs = PyDict::new(py);
        kwargs.set_item("dry_run", dry_run)?;
        self.store.call_method(
            "apply_ops",
            (&self.router, fixture::payload(py, ops)?),
            Some(&kwargs),
        )
    }

    /// Check rollback and connection state, then prove another Store can enter a native batch.
    fn check_exit(
        &self,
        ops: Value,
        dry_run: bool,
        follow_up: &Self,
    ) -> PyResult<Bound<'py, PyAny>> {
        let result = self.apply(ops, dry_run);
        assert!(self.store.getattr("conn")?.is(&self.raw));
        assert!(self.store.getattr("_batch")?.is_none());
        assert!(!self.raw.getattr("in_transaction")?.is_truthy()?);
        let first = follow_up.counted.observed.lock().unwrap().statements.len();
        let reply = follow_up.apply(json!([priority()]), true)?;
        assert_eq!(reply.get_item("applied")?.extract::<usize>()?, 1);
        let observed = follow_up.counted.observed.lock().unwrap();
        assert!(
            observed.statements[first..]
                .iter()
                .any(|stmt| fixture::is_native_item_update(&stmt.sql)),
            "the follow-up Store skipped native batch setup"
        );
        result
    }
}

/// Use the same operation in behavior and reply-parity fixtures.
pub(super) fn cancel() -> Value {
    json!({"op":"cancel", "key":"demo:K0004", "reason":"Fixture retired"})
}

/// Edit a different item to depend on the cancellation candidate.
pub(super) fn edit() -> Value {
    json!({"op":"edit", "key":"demo:K0002", "fields":{"depends_on":["demo:K0004"]}})
}

/// Change a priority independently of the cancellation candidate.
pub(super) fn priority() -> Value {
    json!({"op":"priority", "key":"demo:K0001", "priority":4})
}

/// Visit a row from the real graph reader, without using a row lookup as a substitute.
fn candidate<'py>(graph: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    for row in graph.call0()?.try_iter()? {
        let row = row?;
        if row.get_item("key")?.extract::<String>()? == "demo:K0004" {
            return Ok(row);
        }
    }
    panic!("fixture cancellation candidate is missing")
}

/// Verify the current row state using the graph visible to the next operation.
fn assert_state(graph: &Bound<'_, PyAny>, expected: &str) -> PyResult<()> {
    assert_eq!(
        candidate(graph)?.get_item("state")?.extract::<String>()?,
        expected
    );
    Ok(())
}

/// Run each native-only scenario in an isolated interpreter.
fn check(name: &str, test: impl FnOnce(Case<'_>) -> PyResult<()>) {
    postgres(module_path!(), name, |py| {
        install(py).unwrap();
        test(Case::new(py).unwrap()).unwrap();
    });
}

/// A later edit sees a cancellation in the same transaction.
pub(crate) fn a_change_sees_the_change_before_it() {
    check("a_change_sees_the_change_before_it", |case| {
        let result = case.apply(json!([cancel(), edit()]), true)?;
        let warning = result
            .get_item("results")?
            .get_item(1)?
            .get_item("warnings")?
            .get_item(0)?;
        assert_eq!(
            warning.extract::<String>()?,
            "dropped cancelled dependency demo:K0004"
        );
        Ok(())
    });
}

/// Changes to even the mutable nested values of a detached row stay local.
pub(crate) fn a_caller_that_alters_its_items_changes_nothing_else() {
    check(
        "a_caller_that_alters_its_items_changes_nothing_else",
        |case| {
            let graph = case.store.getattr("_all_items")?.unbind();
            let guard = case.store.getattr("_guarded_op")?.unbind();
            let observe =
                PyCFunction::new_closure(case.store.py(), None, None, move |args, kwargs| {
                    let graph = graph.bind(args.py());
                    let row = candidate(graph)?;
                    row.set_item("state", "cancelled")?;
                    row.get_item("depends_on")?
                        .call_method1("append", ("demo:GOAL",))?;
                    row.get_item("evidence_kinds")?
                        .call_method1("append", ("intruder",))?;
                    let current = candidate(graph)?;
                    assert_eq!(current.get_item("state")?.extract::<String>()?, "open");
                    assert!(current
                        .get_item("depends_on")?
                        .extract::<Vec<String>>()?
                        .is_empty());
                    assert_eq!(
                        current
                            .get_item("evidence_kinds")?
                            .extract::<Vec<String>>()?,
                        ["any"]
                    );
                    guard.bind(args.py()).call(args, kwargs).map(Bound::unbind)
                })?;
            case.store.setattr("_guarded_op", observe)?;
            assert_eq!(
                case.apply(json!([priority()]), true)?
                    .get_item("applied")?
                    .extract::<usize>()?,
                1
            );
            Ok(())
        },
    );
}

/// The next op sees restored rows after a write followed by an op-level refusal.
pub(crate) fn a_refused_change_leaves_no_trace_in_the_held_graph() {
    check(
        "a_refused_change_leaves_no_trace_in_the_held_graph",
        |case| {
            let py = case.store.py();
            let graph = case.store.getattr("_all_items")?;
            let observed_graph = graph.clone().unbind();
            let guard = case.store.getattr("_guarded_op")?.unbind();
            let refused = py
                .import("plangraph.keeper.errors")?
                .getattr("Refused")?
                .unbind();
            let observe = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
                let py = args.py();
                let graph = observed_graph.bind(py);
                if args.get_item(1)?.extract::<usize>()? == 0 {
                    guard.bind(py).call(args, kwargs)?;
                    assert_state(graph, "cancelled")?;
                    let error = refused
                        .bind(py)
                        .call1(("validation", "injected after the write"))?;
                    return Err(PyErr::from_value(error));
                }
                assert_state(graph, "open")?;
                guard.bind(py).call(args, kwargs).map(Bound::unbind)
            })?;
            case.store.setattr("_guarded_op", observe)?;
            let error = case
                .apply(json!([cancel(), priority()]), false)
                .unwrap_err();
            assert_eq!(
                error.value(py).getattr("code")?.extract::<String>()?,
                "validation"
            );
            assert_state(&graph, "open")
        },
    );
}

/// The explicitly supported failure fallback reads the fresh graph in the transaction.
pub(crate) fn an_unreadable_position_reads_inside_the_lock() {
    check("an_unreadable_position_reads_inside_the_lock", |case| {
        let py = case.store.py();
        let execute = case.raw.getattr("_run")?.unbind();
        let raw = case.raw.clone().unbind();
        let unavailable = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            let py = args.py();
            let sql: String = args.get_item(0)?.extract()?;
            if sql == "SELECT pg_current_snapshot()::text" {
                return execute.bind(py).call1(("SELECT 1 / 0",)).map(Bound::unbind);
            }
            if fixture::statements::full_reads(&sql) != (0, 0) {
                assert!(raw.bind(py).getattr("in_transaction")?.is_truthy()?);
            }
            execute.bind(py).call(args, kwargs).map(Bound::unbind)
        })?;
        case.raw.setattr("_run", unavailable)?;
        let reply = case.apply(json!([priority()]), true)?;
        assert_eq!(reply.get_item("applied")?.extract::<usize>()?, 1);
        let counts = case.counted.observed.lock().unwrap().counts;
        assert_eq!((counts.items, counts.edges), (1, 1));
        Ok(())
    });
}

/// Commit, dry run, refusal, timeout and lost connection all clear the batch.
pub(crate) fn the_graph_ends_with_every_way_out() {
    check("the_graph_ends_with_every_way_out", |case| {
        let py = case.store.py();
        let mut follow_up = Case::new(py)?;
        follow_up.counted = fixture::Counted::observe(&follow_up.raw, None, true)?;
        case.check_exit(json!([priority()]), false, &follow_up)?;
        case.check_exit(json!([priority()]), true, &follow_up)?;
        let mut missing = cancel();
        missing["key"] = json!("demo:MISSING");
        let refusal = case
            .check_exit(json!([cancel(), missing]), false, &follow_up)
            .unwrap_err();
        assert!(refusal
            .value(py)
            .is_instance(&py.import("plangraph.keeper.errors")?.getattr("Refused")?)?);
        let errors = [
            py.import("builtins")?
                .call_method1("TimeoutError", ("timeout",))?,
            py.import("plangraph.keeper.errors")?
                .call_method1("ConnectionLost", ("commit",))?,
        ];
        let guarded = case.store.getattr("_guarded_op")?;
        for error in errors {
            let kind = error.get_type();
            let error = error.unbind();
            let original = guarded.clone().unbind();
            let fail = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
                original.bind(args.py()).call(args, kwargs)?;
                Err::<Py<PyAny>, _>(PyErr::from_value(error.bind(args.py()).clone()))
            })?;
            case.store.setattr("_guarded_op", fail)?;
            let result = case
                .check_exit(json!([cancel()]), false, &follow_up)
                .unwrap_err();
            assert!(result.value(py).is_instance(kind.as_any())?);
            case.store.setattr("_guarded_op", &guarded)?;
        }
        assert_state(&case.store.getattr("_all_items")?, "open")
    });
}
