//! Accumulate the verified dispositions from successive Keeper close pages.
use super::{scope, Object, Result, Session};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Pages {
    pub(super) closed: BTreeSet<String>,
    pub(super) pending: BTreeSet<String>,
    pub(super) listed: Vec<Value>,
    pub(super) would_close: Vec<Value>,
    pub(super) deployments: Vec<Value>,
    pub(super) parts: Vec<Value>,
    pub(super) errors: BTreeMap<String, Value>,
}

impl Pages {
    /// Accumulate one validated Keeper reply into the pass's result.
    pub(super) fn add(&mut self, page: &Value) -> Result<()> {
        let rows = |field: &str| {
            page[field]
                .as_array()
                .ok_or_else(|| format!("Keeper close reply omitted {field}"))
        };
        for row in rows("closed")? {
            let key = row["key"]
                .as_str()
                .ok_or("Keeper close reply omitted a key")?;
            self.closed.insert(key.to_owned());
            self.pending.remove(key);
        }
        for field in ["listed", "deployment_pending", "parts", "would_close"] {
            for row in rows(field)? {
                let key = row["key"]
                    .as_str()
                    .ok_or("Keeper close reply omitted a key")?;
                if !self.closed.contains(key) {
                    self.pending.insert(key.to_owned());
                }
            }
        }
        self.listed.extend_from_slice(rows("listed")?);
        self.deployments
            .extend_from_slice(rows("deployment_pending")?);
        self.parts.extend_from_slice(rows("parts")?);
        self.would_close.extend_from_slice(rows("would_close")?);
        if let Some(errors) = page["scan_errors"].as_object() {
            self.errors.extend(errors.clone());
        }
        Ok(())
    }
}

/// Select candidates on a committed reader and apply each delivery on the writer.
pub(super) fn apply_committed<'py>(
    session: &Session<'py>,
    scope: Option<&scope::Selection>,
    principal: &Object<'py>,
    bundle: &Object<'py>,
    after: &Object<'py>,
    seats: &Object<'py>,
) -> Result<Object<'py>> {
    let py = session.py;
    let yes = py.module("builtins")?.attr("True")?;
    let stack = py.module("contextlib")?.method("ExitStack", &[])?;
    let result = (|| {
        let Some(view) = py.open_merge_reader(&stack, &session.server)? else {
            return Ok(None);
        };
        view.attr("__dict__")?.method("update", &[bundle])?;
        py.merge_reader_hooks(&stack, &session.server, &view, Some(principal))?;
        if let Some(scope) = scope {
            scope.bind_page(session, &view, &session.none, after)?;
        }
        let close = py.module("functools")?.attr("partial")?.call(
            &[&view.attr("close_merged_auto")?, principal],
            &[
                ("apply", &yes),
                ("frozen", &yes),
                ("limit", &py.int(scope::PAGE_SIZE as _)?),
                ("after", after),
                ("require_seats", seats),
            ],
        )?;
        close.call_preserving_error(&[], || Ok(()))
    })();
    let result = match result {
        Ok(None) => Err(format!(
            "keeper committed merge close failed: {}",
            py.exception_summary().unwrap_or_else(|error| error)
        )),
        Ok(Some(page)) => Ok(page),
        Err(error) => Err(error),
    };
    let cleanup = stack.attr("close").and_then(|close| {
        if close.call_preserving_error(&[], || Ok(()))?.is_none() {
            return Err(py.exception_summary()?);
        }
        Ok(())
    });
    if let Err(error) = &cleanup {
        if result.is_err() {
            eprintln!(
                "keeper: merge close reader cleanup failed: {}",
                pg_worker_core::redact::redact(error)
            );
        }
    }
    result.and_then(|page| cleanup.map(|()| page))
}
