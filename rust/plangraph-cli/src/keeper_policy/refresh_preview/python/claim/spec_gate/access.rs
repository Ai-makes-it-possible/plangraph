//! The Store connection, lock sections and protected tree the gate reads through.
use super::super::super::{Object, Python, Result};
use super::super::lookup;
use crate::keeper_policy::project_spec_gate::{store::Ledger, Tree};
use serde_json::Value;
use std::path::PathBuf;

/// The relation on the Store's current connection, inside the caller's transaction.
pub(super) struct DbLedger<'py> {
    py: &'py Python,
    conn: Object<'py>,
}

impl<'py> DbLedger<'py> {
    pub(super) fn new(py: &'py Python, store: &Object<'py>) -> Result<Self> {
        Ok(Self {
            py,
            conn: store.attr("conn")?,
        })
    }

    /// Run one statement with text parameters.
    pub(super) fn execute(&self, sql: &str, params: &[&str]) -> Result<Object<'py>> {
        let values = params
            .iter()
            .map(|value| self.py.text(value))
            .collect::<Result<Vec<_>>>()?;
        let tuple = self.py.arguments(&values.iter().collect::<Vec<_>>())?;
        self.conn.method("execute", &[&self.py.text(sql)?, &tuple])
    }

    /// Read text columns; SQL NULL reads as an empty string.
    pub(super) fn query(
        &self,
        sql: &str,
        params: &[&str],
        columns: isize,
    ) -> Result<Vec<Vec<String>>> {
        let rows = self.execute(sql, params)?.method("fetchall", &[])?;
        let count: isize = rows.method("__len__", &[])?.decode_json()?;
        (0..count)
            .map(|index| {
                let row = rows.method("__getitem__", &[&self.py.int(index as _)?])?;
                (0..columns)
                    .map(|column| {
                        let value = row.method("__getitem__", &[&self.py.int(column as _)?])?;
                        let value: Value = value.decode_json()?;
                        Ok(value.as_str().unwrap_or_default().to_owned())
                    })
                    .collect()
            })
            .collect()
    }
}

impl Ledger for DbLedger<'_> {
    fn get(&self, kind: &str, key: &str) -> Result<Option<Value>> {
        let rows = self.query(
            "SELECT body FROM spec_gate_rows WHERE kind=? AND key=?",
            &[kind, key],
            1,
        )?;
        Ok(rows
            .first()
            .and_then(|row| serde_json::from_str(&row[0]).ok()))
    }

    fn put(&self, kind: &str, key: &str, value: &Value) -> Result<()> {
        self.execute(
            "INSERT INTO spec_gate_rows(kind,key,body) VALUES(?,?,?)\
             ON CONFLICT (kind,key) DO UPDATE SET body=excluded.body",
            &[kind, key, &value.to_string()],
        )
        .map(drop)
    }

    fn remove(&self, kind: &str, key: &str) -> Result<()> {
        self.execute(
            "DELETE FROM spec_gate_rows WHERE kind=? AND key=?",
            &[kind, key],
        )
        .map(drop)
    }

    fn list(&self, kind: &str) -> Result<Vec<(String, Value)>> {
        Ok(self
            .query(
                "SELECT key,body FROM spec_gate_rows WHERE kind=? ORDER BY key",
                &[kind],
                2,
            )?
            .into_iter()
            .filter_map(|row| Some((row[0].clone(), serde_json::from_str(&row[1]).ok()?)))
            .collect())
    }
}

/// Run `work` in the Store's write transaction.
pub(super) fn write<T>(
    py: &Python,
    store: &Object<'_>,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let manager = store.method("_write", &[])?;
    py.with(&manager, |_| work())
}

/// Run Git reads without holding the request lock.
pub(super) fn unlocked<T>(py: &Python, work: impl FnOnce() -> Result<T>) -> Result<T> {
    let manager = py
        .module("plangraph.keeper.timing")?
        .method("outside_request_lock", &[])?;
    py.with(&manager, |_| work())
}

/// Pin the protected default ref of the project's registered Git source.
pub(super) fn tree_for(py: &Python, store: &Object<'_>, project: &str) -> Result<Tree> {
    let unreadable = || format!("the protected main ref of {project} is unreadable");
    let git = store.method("_adapter", &[&py.text("git")?])?;
    let pair = py
        .module("plangraph.keeper.context_sources")?
        .method("_repo_ref", &[&git, &py.text(project)?])?;
    let repo = pair.tuple_at(0)?;
    let path: Option<PathBuf> = repo.decode_json()?;
    let path = path.ok_or_else(unreadable)?;
    if git
        .attr("_maybe_fetch")?
        .call_preserving_error(&[&repo], || Ok(()))?
        .is_none()
    {
        py.clear_exception();
    }
    let Some(head) = git
        .attr("ref_commit")?
        .call_preserving_error(&[&repo, &pair.tuple_at(1)?], || Ok(()))?
    else {
        py.clear_exception();
        return Err(unreadable());
    };
    let head: Option<String> = head.decode_json()?;
    Tree::read(&path, &head.ok_or_else(unreadable)?)
}

/// A text field of a Store row; an absent or non-text value reads as empty.
pub(super) fn text(py: &Python, mapping: &Object<'_>, name: &str) -> Result<String> {
    let value: Value = lookup(py, mapping, name)?.decode_json()?;
    Ok(value.as_str().unwrap_or_default().to_owned())
}

/// The claim epoch of an item row.
pub(super) fn epoch(py: &Python, item: &Object<'_>) -> Result<i64> {
    lookup(py, item, "epoch")?.decode_json()
}
