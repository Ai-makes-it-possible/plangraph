//! Keeper rows and their immutable views, indexed by canonical item key.
use super::{baseline::Validated, borrow::Rows, connection::position, delta::Snapshot};
use pyo3::{
    exceptions::PyKeyError,
    prelude::*,
    types::{PyDict, PyList, PyString},
};
use std::collections::{BTreeMap, BTreeSet};

/// A committed or transaction-local graph and the position at which it was read.
pub(super) struct Graph {
    snapshot: Option<(String, Snapshot)>,
    pub(super) prepared: Option<Validated>,
    pub(super) validation_changed: bool,
    rows: BTreeMap<String, Row>,
    fixers: BTreeMap<String, BTreeSet<String>>,
}

struct Row {
    stored: Py<PyDict>,
    frozen: Py<PyAny>,
    deps: Vec<String>,
    fixes: Option<String>,
}

impl Row {
    /// Prepare the immutable view once, whenever the stored row changes.
    fn new(row: Bound<'_, PyDict>) -> PyResult<Self> {
        let fixes = row
            .get_item("fixes")?
            .and_then(|value| value.extract().ok());
        Ok(Self {
            deps: field(&row, "depends_on")?.extract()?,
            fixes: fixes.filter(|_| {
                field(&row, "state").is_ok_and(|state| {
                    state
                        .extract::<String>()
                        .is_ok_and(|state| state != "cancelled")
                })
            }),
            frozen: super::borrow::frozen(&row)?,
            stored: row.unbind(),
        })
    }

    /// A row handed to a mutating caller owns its mutable fields.
    fn detached<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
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
            py.import("copy")?.call_method1("deepcopy", (evidence,))?
        };
        row.set_item("evidence_kinds", evidence)?;
        Ok(row.into_any())
    }

    /// Validation ignores metadata outside the defining graph fields.
    fn same_shape(&self, py: Python<'_>, other: &Self) -> PyResult<bool> {
        if self.deps != other.deps {
            return Ok(false);
        }
        for key in ["kind", "state", "corrects"] {
            if !self
                .stored
                .bind(py)
                .get_item(key)?
                .unwrap_or_else(|| py.None().into_bound(py))
                .eq(other
                    .stored
                    .bind(py)
                    .get_item(key)?
                    .unwrap_or_else(|| py.None().into_bound(py)))?
            {
                return Ok(false);
            }
        }
        Ok(true)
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
        let rows: BTreeMap<String, Row> = rows
            .try_iter()?
            .map(|row| {
                let row = row?.cast_into::<PyDict>()?;
                Ok((field(&row, "key")?.extract()?, Row::new(row)?))
            })
            .collect::<PyResult<_>>()?;
        let py = store.py();
        let prepared = problems
            .map(|problems| -> PyResult<Validated> {
                let before = PyList::new(py, rows.values().map(|row| row.frozen.bind(py)))?;
                Ok((before.into_any().unbind(), problems))
            })
            .transpose()?;
        let mut fixers = BTreeMap::<String, BTreeSet<String>>::new();
        for (key, row) in &rows {
            if let Some(target) = &row.fixes {
                fixers
                    .entry(target.clone())
                    .or_default()
                    .insert(key.clone());
            }
        }
        Ok(Self {
            snapshot,
            prepared,
            validation_changed: false,
            rows,
            fixers,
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
                self.prepared = None;
                self.refresh(store, dirty)?;
            }
        }
        Ok(Some(self))
    }

    /// Make an independent list with immutable views or detached mutable rows.
    pub(super) fn copy(&self, store: &Bound<'_, PyAny>, mode: Rows) -> PyResult<Py<PyAny>> {
        let py = store.py();
        let view = |(key, row): (&String, &Row)| match &mode {
            Rows::Detached => row.detached(py),
            Rows::Edit(edited, _) if edited == key => row.detached(py),
            _ => Ok(row.frozen.bind(py).clone()),
        };
        let rows = if let Some(keys) = self.selection(store, &mode)? {
            keys.iter()
                .filter_map(|key| self.rows.get_key_value(key))
                .map(view)
                .collect::<PyResult<Vec<_>>>()?
        } else {
            self.rows.iter().map(view).collect::<PyResult<Vec<_>>>()?
        };
        Ok(PyList::new(py, rows)?.into_any().unbind())
    }

    /// Return a detached copy for a keyed Store reader.
    pub(super) fn item(&self, py: Python<'_>, key: &str) -> PyResult<Py<PyAny>> {
        match self.rows.get(key) {
            Some(row) => row.detached(py).map(Bound::unbind),
            None => Ok(py.None()),
        }
    }

    /// The outgoing pairs in the current transaction.
    pub(super) fn dependencies(&self, key: &str) -> BTreeSet<String> {
        self.rows
            .get(key)
            .into_iter()
            .flat_map(|row| row.deps.iter().cloned())
            .collect()
    }

    /// Loan the rows that the original local checks can inspect during a deferred validation.
    fn selection(
        &self,
        store: &Bound<'_, PyAny>,
        mode: &Rows,
    ) -> PyResult<Option<BTreeSet<String>>> {
        let mut keys = BTreeSet::new();
        match mode {
            Rows::Edit(key, Some(inputs)) => {
                let Some(row) = self.rows.get(key) else {
                    return Ok(None);
                };
                let project = field(row.stored.bind(store.py()), "project")?;
                let qualify = |target: &String| -> PyResult<String> {
                    store
                        .call_method1("_qualify", (&project, target))?
                        .extract()
                };
                keys.insert(key.clone());
                keys.extend(
                    inputs
                        .deps
                        .iter()
                        .chain(row.deps.iter().filter(|_| inputs.include_current_deps))
                        .map(qualify)
                        .collect::<PyResult<Vec<_>>>()?,
                );
                if let Some(fix) = &row.fixes {
                    self.include_fixers(&mut keys, fix);
                }
                if let Some(fix) = &inputs.fixes {
                    self.include_fixers(&mut keys, &qualify(fix)?);
                }
            }
            Rows::Create { gates, fixes } => {
                self.include_dependencies(&mut keys, gates);
                for fix in fixes {
                    self.include_fixers(&mut keys, fix);
                }
            }
            Rows::Caps { gates, deps } => {
                keys.extend(deps.iter().cloned());
                self.include_dependencies(&mut keys, gates);
            }
            _ => return Ok(None),
        }
        Ok(Some(keys))
    }

    /// Include gates and the rows used to count their unfinished dependencies.
    fn include_dependencies(&self, keys: &mut BTreeSet<String>, gates: &BTreeSet<String>) {
        for gate in gates {
            keys.insert(gate.clone());
            if let Some(row) = self.rows.get(gate) {
                keys.extend(row.deps.iter().cloned());
            }
        }
    }

    /// The original fix-limit check needs the target and each live item fixing it.
    fn include_fixers(&self, keys: &mut BTreeSet<String>, target: &str) {
        keys.insert(target.into());
        if let Some(fixers) = self.fixers.get(target) {
            keys.extend(fixers.iter().cloned());
        }
    }

    /// Refresh only rows whose item or outgoing edges were actually written.
    pub(super) fn refresh(
        &mut self,
        store: &Bound<'_, PyAny>,
        dirty: BTreeSet<String>,
    ) -> PyResult<()> {
        for key in dirty {
            let row = store.call_method1("_native_batch_db_item", (&key,))?;
            let next = (!row.is_none())
                .then(|| Row::new(row.cast_into::<PyDict>()?))
                .transpose()?;
            let prior = self.rows.remove(&key);
            self.validation_changed |= match (&prior, &next) {
                (Some(prior), Some(next)) => !prior.same_shape(store.py(), next)?,
                (None, None) => false,
                _ => true,
            };
            if let Some(fix) = prior.and_then(|prior| prior.fixes) {
                if let Some(keys) = self.fixers.get_mut(&fix) {
                    keys.remove(&key);
                    if keys.is_empty() {
                        self.fixers.remove(&fix);
                    }
                }
            }
            if let Some(next) = next {
                if let Some(fix) = &next.fixes {
                    self.fixers
                        .entry(fix.clone())
                        .or_default()
                        .insert(key.clone());
                }
                self.rows.insert(key, next);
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
