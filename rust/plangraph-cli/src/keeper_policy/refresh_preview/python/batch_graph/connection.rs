//! Keep SQL as the source of truth, including writes since the last graph read.
use super::{baseline::Validated, borrow, graph::Graph, sql::untracked_write, ACTIVE};
#[cfg(test)]
use pyo3::types::{PyCFunction, PyString};
use pyo3::{
    prelude::*,
    types::{PyDict, PyTuple},
};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};

/// Whether the original connection uses the Postgres adapter.
#[cfg(test)]
pub(super) fn postgres(conn: &Bound<'_, PyAny>) -> bool {
    conn.getattr("backend")
        .and_then(|value| value.extract::<String>())
        .is_ok_and(|kind| kind == "postgres")
}

/// Return the position only if the backend can answer it.
pub(super) fn position(conn: &Bound<'_, PyAny>) -> Option<String> {
    #[cfg(test)]
    if !postgres(conn) {
        return sqlite_position(conn);
    }
    conn.call_method1("execute", ("SELECT pg_current_snapshot()::text",))
        .and_then(|cursor| cursor.call_method0("fetchone"))
        .and_then(|row| row.get_item(0))
        .and_then(|value| value.extract())
        .ok()
}

/// Include writes made through both the fixture connection and a second connection.
#[cfg(test)]
fn sqlite_position(conn: &Bound<'_, PyAny>) -> Option<String> {
    let version = conn
        .call_method1("execute", ("PRAGMA data_version",))
        .and_then(|cursor| cursor.call_method0("fetchone"))
        .and_then(|row| row.get_item(0))
        .and_then(|value| value.extract::<i64>())
        .ok()?;
    let own = conn
        .getattr("total_changes")
        .and_then(|value| value.extract::<i64>())
        .ok()?;
    Some(format!("{version}:{own}"))
}

/// Recover from a failed position read without leaving Postgres's transaction aborted.
fn position_in_transaction(conn: &Bound<'_, PyAny>) -> PyResult<Option<String>> {
    #[cfg(test)]
    if !postgres(conn) {
        return Ok(position(conn));
    }
    conn.call_method1("execute", ("SAVEPOINT keeper_batch_op",))?;
    let observed = position(conn);
    if observed.is_none() {
        conn.call_method1("execute", ("ROLLBACK TO SAVEPOINT keeper_batch_op",))?;
    }
    conn.call_method1("execute", ("RELEASE SAVEPOINT keeper_batch_op",))?;
    Ok(observed)
}

#[derive(Default)]
struct State {
    graph: Option<Graph>,
    early: Option<Graph>,
    dirty: BTreeSet<String>,
    saved: Option<BTreeSet<String>>,
    baseline: Option<Validated>,
    active: bool,
}

/// A transparent adapter for the batch's own calls to the write connection.
pub(super) struct BatchConnection {
    conn: Py<PyAny>,
    state: Mutex<State>,
}

impl BatchConnection {
    /// An HTTP request may already have a graph from its independent read connection.
    pub(super) fn new(conn: Py<PyAny>, early: Option<Graph>) -> Self {
        Self {
            conn,
            state: Mutex::new(State {
                early,
                ..State::default()
            }),
        }
    }

    /// Postgres executes through the native class hook, on its original instance.
    #[cfg(test)]
    pub(super) fn postgres(&self, py: Python<'_>) -> bool {
        let conn = self.conn.bind(py);
        py.import("plangraph.keeper.db_pg")
            .and_then(|module| module.getattr("PgConnection"))
            .and_then(|class| conn.is_instance(&class))
            .unwrap_or(false)
    }

    /// Install one execute callable on a proxy over the original DB connection.
    #[cfg(test)]
    pub(super) fn proxy(self: &Arc<Self>, store: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let py = store.py();
        let proxy = store.getattr("_native_batch_connection_type")?.call0()?;
        proxy.setattr("_conn", self.conn.bind(py))?;
        let adapter = Arc::clone(self);
        let execute = PyCFunction::new_closure(py, None, None, move |args, _| {
            let sql = args.get_item(0)?.extract::<String>()?;
            let params = (args.len() > 1).then(|| args.get_item(1)).transpose()?;
            let run = |statement: &str| {
                let conn = adapter.conn.bind(args.py());
                if let Some(params) = params {
                    conn.call_method1("execute", (statement, params))
                } else {
                    conn.call_method1("execute", (statement,))
                }
            };
            let owner = ACTIVE.with(|scope| {
                scope
                    .borrow()
                    .as_ref()
                    .is_some_and(|(_, current)| Arc::ptr_eq(current, &adapter))
            });
            if owner {
                adapter.execute(&sql, run)
            } else {
                run(&sql).map(Bound::unbind)
            }
        })?;
        proxy.setattr("execute", execute)?;
        Ok(proxy.unbind())
    }

    /// Borrow prefetched rows without consuming the later transaction baseline.
    pub(super) fn early_items(&self, py: Python<'_>) -> PyResult<Option<Py<PyAny>>> {
        let state = self.state.lock().unwrap();
        state
            .early
            .as_ref()
            .filter(|_| !state.active)
            .map(|graph| graph.copy(py, borrow::Rows::ReadOnly))
            .transpose()
    }

    /// Scope graph replies to the active transaction and load before the first read.
    pub(super) fn items(&self, store: &Bound<'_, PyAny>) -> PyResult<Option<Py<PyAny>>> {
        if !self.in_transaction() {
            return Ok(None);
        }
        self.with_graph(store, |graph| {
            let py = store.py();
            let copy = graph.copy(py, borrow::mode())?;
            if let Some(problems) = graph.problems.take() {
                self.state.lock().unwrap().baseline = Some((copy.clone_ref(py), problems));
            }
            Ok(copy)
        })
        .map(Some)
    }

    /// Whether the original Keeper transaction that owns the graph has begun.
    pub(super) fn in_transaction(&self) -> bool {
        self.state.lock().unwrap().active
    }

    /// The baseline belongs to the before copy returned to the current batch.
    pub(super) fn baseline(&self, py: Python<'_>) -> Option<Validated> {
        self.state
            .lock()
            .unwrap()
            .baseline
            .as_ref()
            .map(|(before, problems)| (before.clone_ref(py), problems.clone_ref(py)))
    }

    /// Assemble the subset used by the existing dependency count and state checks.
    pub(super) fn dependency_index<'py>(
        &self,
        store: &Bound<'py, PyAny>,
        key: &str,
        deps: &Bound<'py, PyAny>,
        derived: bool,
    ) -> PyResult<(Bound<'py, PyDict>, Bound<'py, PyAny>)> {
        self.with_graph(store, |graph| {
            graph.dependency_index(store.py(), key, deps, derived)
        })
    }

    /// Give a reader the current graph without holding the Rust state lock across SQL.
    fn with_graph<T>(
        &self,
        store: &Bound<'_, PyAny>,
        read: impl FnOnce(&mut Graph) -> PyResult<T>,
    ) -> PyResult<T> {
        let (mut graph, early, dirty) = {
            let mut state = self.state.lock().unwrap();
            (
                state.graph.take(),
                state.early.take(),
                std::mem::take(&mut state.dirty),
            )
        };
        if graph.is_none() {
            if let Some(early) = early {
                let observed = position_in_transaction(self.conn.bind(store.py()))?;
                graph = early.reconcile(store, observed)?;
            }
        }
        let mut graph = match graph {
            Some(mut graph) => {
                graph.refresh(store, dirty)?;
                graph
            }
            None => Graph::read(store, None)?,
        };
        let result = read(&mut graph);
        self.state.lock().unwrap().graph = Some(graph);
        result
    }

    /// Retain affected keys from graph writes without guessing from the operation's input.
    fn execute<'py>(
        &self,
        sql: &str,
        run: impl FnOnce(&str) -> PyResult<Bound<'py, PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        let normalized = sql.trim().trim_end_matches(';').to_ascii_uppercase();
        let control = normalized.as_str();
        let active = self.state.lock().unwrap().active;
        let change = active.then(|| change_column(control)).flatten();
        let returning;
        let statement = if let Some(column) = change {
            returning = format!("{} RETURNING {column}", sql.trim().trim_end_matches(';'));
            &returning
        } else {
            sql
        };
        let cursor = run(statement)?;
        if change.is_some() {
            let keys = cursor
                .call_method0("fetchall")?
                .try_iter()?
                .map(|row| row?.get_item(0)?.extract::<String>())
                .collect::<PyResult<Vec<_>>>()?;
            let mut state = self.state.lock().unwrap();
            state.dirty.extend(keys.iter().cloned());
            if let Some(saved) = state.saved.as_mut() {
                saved.extend(keys);
            }
        }
        let mut state = self.state.lock().unwrap();
        match control {
            "BEGIN IMMEDIATE" => state.active = true,
            "SAVEPOINT KEEPER_BATCH_OP" => state.saved = Some(BTreeSet::new()),
            "ROLLBACK TO SAVEPOINT KEEPER_BATCH_OP" => {
                if let Some(saved) = state.saved.take() {
                    state.dirty.extend(saved);
                }
            }
            "RELEASE SAVEPOINT KEEPER_BATCH_OP" => state.saved = None,
            "COMMIT" | "ROLLBACK" => {
                state.active = false;
                state.graph = None;
            }
            _ if active && change.is_none() && untracked_write(control) => {
                state.graph = None;
                state.early = None;
            }
            _ => {}
        }
        Ok(cursor.unbind())
    }
}

/// Observe only the selected Postgres writer on the batch's own thread.
pub(super) fn postgres_execute(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let py = args.py();
    let conn = args.get_item(0)?;
    let adapter = ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .filter(|(_, adapter)| adapter.conn.bind(py).is(&conn))
            .map(|(_, adapter)| Arc::clone(adapter))
    });
    if let Some(adapter) = adapter {
        if args.len() > 1 && kwargs.is_none_or(PyDictMethods::is_empty) {
            let sql = args.get_item(1)?.extract::<String>()?;
            return adapter.execute(&sql, |statement| {
                if args.len() == 3 {
                    original.call1((&conn, statement, args.get_item(2)?))
                } else {
                    original.call1((&conn, statement))
                }
            });
        }
    }
    original.call(args, kwargs).map(Bound::unbind)
}

/// Forward connection attributes that the batch does not replace.
#[cfg(test)]
pub(super) fn proxy_type(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let forward = PyCFunction::new_closure(py, None, None, |args, _| {
        let name = args.get_item(1)?.cast_into::<PyString>()?;
        Ok::<_, PyErr>(args.get_item(0)?.getattr("_conn")?.getattr(name)?.unbind())
    })?;
    let methods = PyDict::new(py);
    let forward = py
        .import("functools")?
        .call_method1("partialmethod", (forward,))?;
    methods.set_item("__getattr__", forward)?;
    py.import("builtins")?.getattr("type")?.call1((
        "NativeBatchConnection",
        pyo3::types::PyTuple::empty(py),
        methods,
    ))
}

/// Existing graph mutations never change the item key or the source of an edge.
fn change_column(sql: &str) -> Option<&'static str> {
    if sql.contains(" RETURNING ") {
        return None;
    }
    if sql.starts_with("INSERT INTO ITEMS(")
        || sql.starts_with("DELETE FROM ITEMS ")
        || sql.starts_with("UPDATE ITEMS SET ") && !sets_column(sql, "KEY")
    {
        Some("key")
    } else if sql.starts_with("INSERT INTO EDGES(")
        || sql.starts_with("DELETE FROM EDGES ")
        || sql.starts_with("UPDATE EDGES SET ") && !sets_column(sql, "SRC")
    {
        Some("src")
    } else {
        None
    }
}

/// A key-changing statement requires a fresh graph because RETURNING gives only the new key.
fn sets_column(sql: &str, column: &str) -> bool {
    sql.split_once(" SET ")
        .map(|(_, set)| set.split(" WHERE ").next().unwrap_or(set))
        .is_some_and(|set| {
            set.split(',')
                .filter_map(|assignment| assignment.split_once('='))
                .any(|(name, _)| name.trim() == column)
        })
}
