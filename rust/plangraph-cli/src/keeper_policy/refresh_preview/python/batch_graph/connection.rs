//! Keep SQL as the source of truth, including writes since the last graph read.
mod hooks;

use super::{
    baseline::Validated,
    borrow,
    edge_edit::{EdgeEdit, Rewrite},
    graph::Graph,
    sql::untracked_write,
};
pub(super) use hooks::postgres_execute;
use pyo3::{
    prelude::*,
    types::{PyDict, PyTuple},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

/// Check whether the connection can supply a PostgreSQL snapshot position.
pub(super) fn position_readable(conn: &Bound<'_, PyAny>) -> bool {
    conn.call_method1("execute", ("SELECT pg_current_snapshot()::text",))
        .and_then(|cursor| cursor.call_method0("fetchone"))
        .and_then(|row| row.get_item(0))
        .and_then(|value| value.extract::<String>())
        .is_ok()
}

/// Recover from a failed position read without leaving Postgres's transaction aborted.
fn position_readable_in_transaction(conn: &Bound<'_, PyAny>) -> PyResult<bool> {
    conn.call_method1("execute", ("SAVEPOINT keeper_batch_op",))?;
    let readable = position_readable(conn);
    if !readable {
        conn.call_method1("execute", ("ROLLBACK TO SAVEPOINT keeper_batch_op",))?;
    }
    conn.call_method1("execute", ("RELEASE SAVEPOINT keeper_batch_op",))?;
    Ok(readable)
}

#[derive(Default)]
struct State {
    graph: Option<Graph>,
    early: Option<Graph>,
    dirty: BTreeSet<String>,
    saved: Option<BTreeSet<String>>,
    baseline: Option<Validated>,
    aliases: BTreeMap<String, String>,
    unlocked: BTreeSet<String>,
    edges: Option<EdgeEdit>,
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

    /// Borrow prefetched rows without consuming the later transaction baseline.
    pub(super) fn early_items(&self, store: &Bound<'_, PyAny>) -> PyResult<Option<Py<PyAny>>> {
        let state = self.state.lock().unwrap();
        state
            .early
            .as_ref()
            .filter(|_| !state.active)
            .map(|graph| match &graph.prepared {
                Some((before, _)) => Ok(before.clone_ref(store.py())),
                None => graph.copy(store, borrow::Rows::ReadOnly),
            })
            .transpose()
    }

    /// Scope graph replies to the active transaction and load before the first read.
    pub(super) fn items(&self, store: &Bound<'_, PyAny>) -> PyResult<Option<Py<PyAny>>> {
        if !self.in_transaction() {
            return Ok(None);
        }
        self.with_graph(store, |graph| {
            let py = store.py();
            if let Some((before, problems)) = graph.prepared.take() {
                self.state.lock().unwrap().baseline = Some((before.clone_ref(py), problems));
                return Ok(before);
            }
            graph.copy(store, borrow::mode())
        })
        .map(Some)
    }

    /// A keyed read uses the reconciled graph, including writes from earlier operations.
    pub(super) fn item(&self, store: &Bound<'_, PyAny>, key: &str) -> PyResult<Py<PyAny>> {
        self.with_graph(store, |graph| graph.item(store.py(), key))
    }

    /// Return the final rows or the verified original list if validation fields stayed equal.
    pub(super) fn final_items(&self, store: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let before = self.baseline(store.py());
        self.with_graph(store, |graph| {
            if let Some((before, _)) = before.filter(|_| !graph.validation_changed) {
                return Ok(before);
            }
            graph.copy(store, borrow::Rows::ReadOnly)
        })
    }

    /// Read an alias result already obtained in this transaction.
    pub(super) fn alias(&self, key: &str) -> Option<String> {
        self.state.lock().unwrap().aliases.get(key).cloned()
    }

    /// Reuse the Store's alias-chain answer for the same key.
    pub(super) fn remember_alias(&self, key: String, resolved: String) {
        self.state.lock().unwrap().aliases.insert(key, resolved);
    }

    /// History checks for keys already verified since the last event write.
    pub(super) fn unlocked(&self, key: &str) -> bool {
        self.state.lock().unwrap().unlocked.contains(key)
    }

    /// Record only a successful history check.
    pub(super) fn remember_unlocked(&self, key: String) {
        self.state.lock().unwrap().unlocked.insert(key);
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

    /// Stage only the changed edge pairs after the Store has checked the replacement.
    pub(super) fn stage_edges(
        &self,
        store: &Bound<'_, PyAny>,
        key: &str,
        proposed: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let current = self.with_graph(store, |graph| Ok(graph.dependencies(key)))?;
        let next: BTreeSet<String> = proposed.extract::<Vec<String>>()?.into_iter().collect();
        self.state.lock().unwrap().edges = Some(EdgeEdit::new(key, current, next));
        Ok(())
    }

    /// Give a reader the current graph without holding the Rust state lock across SQL.
    fn with_graph<T>(
        &self,
        store: &Bound<'_, PyAny>,
        read: impl FnOnce(&mut Graph) -> PyResult<T>,
    ) -> PyResult<T> {
        let (graph, early, dirty) = {
            let mut state = self.state.lock().unwrap();
            (
                state.graph.take(),
                state.early.take(),
                std::mem::take(&mut state.dirty),
            )
        };
        let graph = match (graph, early) {
            (None, Some(early))
                if position_readable_in_transaction(self.conn.bind(store.py()))? =>
            {
                early.reconcile(store)?
            }
            (graph, _) => graph,
        };
        let mut graph = match graph {
            Some(mut graph) => {
                graph.refresh(store, dirty)?;
                graph
            }
            None => Graph::read(store, false)?,
        };
        let result = read(&mut graph);
        self.state.lock().unwrap().graph = Some(graph);
        result
    }

    /// Retain affected keys from graph writes without guessing from the operation's input.
    fn execute<'py>(
        &self,
        py: Python<'py>,
        sql: &str,
        params: Option<&Bound<'py, PyAny>>,
        run: impl FnOnce(&str, Option<&Bound<'py, PyAny>>) -> PyResult<Py<PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        let normalized = sql.trim().trim_end_matches(';').to_ascii_uppercase();
        let control = normalized.as_str();
        let (active, rewrite) = {
            let state = self.state.lock().unwrap();
            let rewrite = state
                .edges
                .as_ref()
                .map_or(Ok(Rewrite::Original), |edges| {
                    edges.rewrite(control, params)
                })?;
            (state.active, rewrite)
        };
        let change = active.then(|| change_column(control)).flatten();
        let returning;
        let rewritten;
        let (sql, params) = match &rewrite {
            Rewrite::Original => (sql, params),
            Rewrite::Skip => {
                return py
                    .import("plangraph.keeper.db_pg")?
                    .getattr("PgCursor")?
                    .call1((PyTuple::empty(py), 0))
                    .map(Bound::unbind)
            }
            Rewrite::Delete { sql, keys } => {
                rewritten = PyTuple::new(py, keys)?.into_any();
                (sql.as_str(), Some(&rewritten))
            }
        };
        let statement = if let Some(column) = change {
            returning = format!("{} RETURNING {column}", sql.trim().trim_end_matches(';'));
            &returning
        } else {
            sql
        };
        let cursor = run(statement, params)?;
        if change.is_some() {
            let keys = cursor
                .bind(py)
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
        if active && !control.starts_with("SELECT ") {
            if control.contains("INTO EVENTS")
                || control.contains("UPDATE EVENTS")
                || control.contains("FROM EVENTS")
            {
                state.unlocked.clear();
            }
            if control.contains("INTO ALIASES")
                || control.contains("UPDATE ALIASES")
                || control.contains("FROM ALIASES")
            {
                state.aliases.clear();
            }
        }
        match control {
            "BEGIN IMMEDIATE" => state.active = true,
            "SAVEPOINT KEEPER_BATCH_OP" => {
                state.edges = None;
                state.saved = Some(BTreeSet::new());
            }
            "ROLLBACK TO SAVEPOINT KEEPER_BATCH_OP" => {
                state.edges = None;
                state.aliases.clear();
                state.unlocked.clear();
                if let Some(saved) = state.saved.take() {
                    state.dirty.extend(saved);
                }
            }
            "RELEASE SAVEPOINT KEEPER_BATCH_OP" => {
                state.edges = None;
                state.saved = None;
            }
            "COMMIT" | "ROLLBACK" => {
                state.active = false;
                state.graph = None;
                state.edges = None;
            }
            _ if active && change.is_none() && untracked_write(control) => {
                state.graph = None;
                state.early = None;
                state.baseline = None;
            }
            _ => {}
        }
        Ok(cursor)
    }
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
