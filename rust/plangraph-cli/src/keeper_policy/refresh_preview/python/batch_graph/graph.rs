//! Keeper rows and their immutable views, indexed by canonical item key.
use super::{borrow, connection::position, delta::Snapshot};
use pyo3::{
    exceptions::PyKeyError,
    prelude::*,
    types::{PyDict, PyList, PyString},
};
use std::collections::{BTreeMap, BTreeSet};

/// A committed or transaction-local graph and the position at which it was read.
pub(super) struct Graph {
    snapshot: Option<(String, Snapshot)>,
    pub(super) problems: Option<Py<PyAny>>,
    rows: BTreeMap<String, Row>,
}

struct Row {
    stored: Py<PyDict>,
    frozen: Py<PyAny>,
}

impl Row {
    /// Prepare the immutable view once, whenever the stored row changes.
    fn new(row: Bound<'_, PyDict>) -> PyResult<Self> {
        Ok(Self {
            frozen: borrow::frozen(&row)?,
            stored: row.unbind(),
        })
    }

    /// A row handed to a mutating caller owns its mutable fields.
    fn detached<'py>(
        &self,
        py: Python<'py>,
        deepcopy: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let row = self.stored.bind(py).copy()?;
        let deps = field(&row, "depends_on")?;
        let evidence = field(&row, "evidence_kinds")?.cast_into::<PyList>()?;
        row.set_item("depends_on", deps.call_method0("copy")?)?;
        let evidence = if evidence
            .iter()
            .all(|entry| entry.is_instance_of::<PyString>())
        {
            evidence.call_method0("copy")?
        } else {
            deepcopy.call1((evidence,))?
        };
        row.set_item("evidence_kinds", evidence)?;
        Ok(row.into_any())
    }
}

impl Graph {
    /// Use the Keeper hydrator for both the committed and transaction-local graph.
    pub(super) fn read(store: &Bound<'_, PyAny>, position: Option<String>) -> PyResult<Self> {
        let deps = store.call_method0("_build_dep_map")?;
        let (rows, snapshot) = if let Some(position) = position {
            let (rows, snapshot) = Snapshot::read(store, &deps.cast_into::<PyDict>()?)?;
            (rows.into_any(), Some((position, snapshot)))
        } else {
            (store.call_method1("_build_items", (deps,))?, None)
        };
        let problems = if snapshot.is_some() {
            Some(
                store
                    .py()
                    .import("plangraph.views")?
                    .call_method1("validate", (&rows,))?
                    .unbind(),
            )
        } else {
            None
        };
        let rows = rows
            .try_iter()?
            .map(|row| {
                let row = row?.cast_into::<PyDict>()?;
                Ok((field(&row, "key")?.extract()?, Row::new(row)?))
            })
            .collect::<PyResult<_>>()?;
        Ok(Self {
            snapshot,
            problems,
            rows,
        })
    }

    /// Take an early snapshot only when both position reads agree.
    pub(super) fn committed(store: &Bound<'_, PyAny>) -> PyResult<Option<Self>> {
        let conn = store.getattr("conn")?;
        let Some(before) = position(&conn) else {
            return Ok(None);
        };
        let graph = Self::read(store, Some(before.clone()))?;
        Ok((position(&conn).as_ref() == Some(&before)).then_some(graph))
    }

    /// Keep the prefetched rows and rehydrate only keys changed by another writer.
    pub(super) fn reconcile(
        mut self,
        store: &Bound<'_, PyAny>,
        observed: Option<String>,
    ) -> PyResult<Option<Self>> {
        let Some(((position, snapshot), observed)) = self.snapshot.take().zip(observed) else {
            return Ok(None);
        };
        if position != observed {
            let dirty = snapshot.changed(&store.getattr("conn")?)?;
            if !dirty.is_empty() {
                // The pre-lock validation referred to the previous graph.
                self.problems = None;
                self.refresh(store, dirty)?;
            }
        }
        Ok(Some(self))
    }

    /// Make an independent list with immutable views or detached mutable rows.
    pub(super) fn copy(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let mode = borrow::mode();
        let deepcopy = py.import("copy")?.getattr("deepcopy")?;
        let mut rows = Vec::with_capacity(self.rows.len());
        for (key, row) in &self.rows {
            let view = match &mode {
                borrow::Rows::Detached => row.detached(py, &deepcopy)?,
                borrow::Rows::Edit(edited) if edited == key => row.detached(py, &deepcopy)?,
                _ => row.frozen.bind(py).clone(),
            };
            rows.push(view);
        }
        Ok(PyList::new(py, rows)?.into_any().unbind())
    }

    /// Refresh only rows whose item or outgoing edges were actually written.
    pub(super) fn refresh(
        &mut self,
        store: &Bound<'_, PyAny>,
        dirty: BTreeSet<String>,
    ) -> PyResult<()> {
        for key in dirty {
            let row = store.call_method1("_item", (&key,))?;
            if row.is_none() {
                self.rows.remove(&key);
            } else {
                self.rows.insert(key, Row::new(row.cast_into::<PyDict>()?)?);
            }
        }
        Ok(())
    }

    /// Only current and proposed dependencies can influence the cap check.
    pub(super) fn dependency_index<'py>(
        &self,
        py: Python<'py>,
        key: &str,
        deps: &Bound<'py, PyAny>,
        derived: bool,
    ) -> PyResult<(Bound<'py, PyDict>, Bound<'py, PyAny>)> {
        let previous = if derived {
            let item = self
                .rows
                .get(key)
                .ok_or_else(|| PyKeyError::new_err(key.to_owned()))?;
            item.frozen.bind(py).get_item("depends_on")?
        } else {
            py.None().into_bound(py)
        };
        let index = PyDict::new(py);
        for keys in [Some(deps), derived.then_some(&previous)]
            .into_iter()
            .flatten()
        {
            for key in keys.try_iter()? {
                let key = key?.cast_into::<PyString>()?;
                if let Some(row) = self.rows.get(key.to_str()?) {
                    index.set_item(key, row.frozen.bind(py))?;
                }
            }
        }
        Ok((index, previous))
    }
}

/// Read a required field from a hydrated Keeper row.
fn field<'py>(row: &Bound<'py, PyDict>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    row.get_item(name)?
        .ok_or_else(|| PyKeyError::new_err(name.to_owned()))
}
