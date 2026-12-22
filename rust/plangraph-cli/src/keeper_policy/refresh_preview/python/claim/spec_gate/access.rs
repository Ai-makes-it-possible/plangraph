//! The Store connection, lock sections and protected tree the gate reads through.
use super::super::super::{Object, Python, Result};
use super::super::lookup;
use crate::keeper_policy::project_spec_gate::{
    store::{Judged, Ledger},
    Tree,
};
use serde_json::Value;
use std::{collections::BTreeMap, path::PathBuf};

/// A Python exception is pending; the callback boundary lets it through unchanged.
const PENDING: &str = "a Store call raised";

/// Call a Store method, leaving its exception pending.
pub(super) fn call_store<'py>(
    target: &Object<'py>,
    name: &str,
    args: &[&Object<'py>],
) -> Result<Object<'py>> {
    target
        .attr(name)?
        .call_preserving_error(args, || Ok(()))?
        .ok_or_else(|| PENDING.into())
}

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
        call_store(&self.conn, "execute", &[&self.py.text(sql)?, &tuple])
    }

    /// Read text columns; SQL NULL reads as an empty string.
    pub(super) fn query(
        &self,
        sql: &str,
        params: &[&str],
        columns: isize,
    ) -> Result<Vec<Vec<String>>> {
        let rows = call_store(&self.execute(sql, params)?, "fetchall", &[])?;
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

/// Run `work` in the Store's write transaction. Every failure reaches the transaction's exit, so
/// nothing of it commits, and a pending exception keeps its class for the callback's caller.
pub(super) fn write<T>(
    py: &Python,
    store: &Object<'_>,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let manager = store.method("_write", &[])?;
    let exit = manager.attr("__exit__")?;
    call_store(&manager, "__enter__", &[])?;
    let none = py.module("builtins")?.attr("None")?;
    let nones = py.arguments(&[&none, &none, &none])?;
    let value = match work() {
        Ok(value) => value,
        Err(error) => {
            // The exit rolls back only on an exception; a Rust error gets one of its own.
            let own = !py.pending();
            if own {
                py.raise_runtime_error(&error)?;
            }
            py.unwind_error(&exit, &nones)?;
            if own {
                py.clear_exception();
            }
            return Err(error);
        }
    };
    match exit.forward_preserving_error(&nones, || Ok(()))? {
        Some(_) => Ok(value),
        None => Err(PENDING.into()),
    }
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
    let head = head.ok_or_else(unreadable)?;
    py.native(|| Tree::read(&path, &head))
}

/// What reading one key on its project's main gave.
pub(super) type Read = std::result::Result<Judged, String>;

/// Read each key on one pinned main per project, holding neither the request lock nor, for the
/// Git work, the interpreter lock.
pub(super) fn judge(py: &Python, store: &Object<'_>, keys: &[String]) -> Result<Vec<Read>> {
    unlocked(py, || {
        let mut trees = BTreeMap::new();
        Ok(keys
            .iter()
            .map(|key| {
                let project = key.split_once(':').map_or("", |parts| parts.0);
                let tree = trees
                    .entry(project)
                    .or_insert_with(|| tree_for(py, store, project));
                tree.as_ref()
                    .map(|tree| py.native(|| Judged::read(tree.clone(), key)))
                    .map_err(Clone::clone)
            })
            .collect())
    })
}

/// `judge` for one key.
pub(super) fn judge_one(py: &Python, store: &Object<'_>, key: &str) -> Result<Read> {
    judge(py, store, &[key.to_owned()])?
        .pop()
        .ok_or_else(|| "no spec reading".into())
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
