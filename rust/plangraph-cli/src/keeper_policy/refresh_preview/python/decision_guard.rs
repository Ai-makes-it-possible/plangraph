//! Serve one read of the protected decision log to a whole batch, and check inside Keeper's write
//! transaction that the item's note is still the one the close was prepared from.
use super::super::{
    batch::{invoke, method},
    decision_reads::{field, says, text},
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::decision_sync::Held;
use serde_json::Value;
use std::{cell::RefCell, ptr};

#[cfg(test)]
#[path = "decision_guard_row_tests.rs"]
mod row_tests;

static GUARD: MethodDef = method(c"native_guard_decision_op", run_op);

/// The text of the protected log, or why no close may be built from it.
pub(super) type Document = std::result::Result<String, &'static str>;

impl Python {
    /// Take a pending refusal's text. Any other error, a lost database connection for example, stays
    /// pending and reaches the caller as itself.
    pub(super) fn take_refusal(&self) -> Result<Option<String>> {
        self.take_instance("plangraph.keeper.errors", "Refused")
    }

    /// Take the pending error's text if it is an instance of the named class, else leave it pending.
    /// The class is looked up only after the error is fetched: Python runs nothing while one pends.
    fn take_instance(&self, module: &str, name: &str) -> Result<Option<String>> {
        let (kind, error, trace) = self.take_exception()?;
        let read = (|| {
            let class = self.module(module)?.attr(name)?;
            let builtins = self.module("builtins")?;
            if !builtins.method("isinstance", &[&error, &class])?.truth()? {
                return Ok(None);
            }
            self.decode(&builtins.method("str", &[&error])?).map(Some)
        })();
        if !matches!(read, Ok(Some(_))) {
            // Every other outcome, a failed lookup too, leaves the original error pending.
            let traceback = trace.as_ref().map_or(ptr::null_mut(), |one| one.value);
            unsafe { (self.0.restore_error)(kind.value, error.value, traceback) };
            // The restored exception keeps these references.
            std::mem::forget((kind, error, trace));
        }
        read
    }
}

/// What one added close was prepared from.
pub(super) struct Bound {
    pub(super) key: String,
    /// The note that the added edit writes.
    pub(super) note: String,
    /// The note the item holds when that edit runs.
    pub(super) expected: String,
}

thread_local! {
    /// The closes that the request on this thread is applying.
    static BOUND: RefCell<Vec<Bound>> = const { RefCell::new(Vec::new()) };
}

/// Keep the checks in force until the request is answered.
pub(super) struct Checks;

impl Checks {
    pub(super) fn of(bound: Vec<Bound>) -> Self {
        BOUND.with(|all| *all.borrow_mut() = bound);
        Self
    }

    /// Take the closes back, to try again without one of them.
    pub(super) fn take() -> Vec<Bound> {
        BOUND.with(|all| all.take())
    }
}

impl Drop for Checks {
    fn drop(&mut self) {
        BOUND.with(|all| all.borrow_mut().clear());
    }
}

/// Wrap the single step of Keeper's batch once per interpreter.
pub(super) fn install(py: &Python) -> Result<()> {
    let class = py.module("plangraph.keeper.store_ops")?.attr("OpsMixin")?;
    let original = class.attr("_run_op")?;
    let guard = py.scoped_callable(&GUARD, &original)?;
    let bound = py.module("functools")?.method("partialmethod", &[&guard])?;
    class.set("_run_op", &bound)
}

/// Run `work` inside a context manager and leave it also when `work` left a Python error pending.
pub(super) fn within<'py, T>(
    py: &'py Python,
    manager: &Object<'py>,
    work: impl FnOnce() -> Result<Option<T>>,
) -> Result<Option<T>> {
    let none = py.module("builtins")?.attr("None")?;
    manager.method("__enter__", &[])?;
    let leave = || manager.method("__exit__", &[&none, &none, &none]).map(drop);
    match work() {
        Ok(None) => {
            py.preserve_error(leave)?;
            Ok(None)
        }
        result => {
            leave()?;
            result
        }
    }
}

/// Fetch and read the log once, without the request lock. The caller holds the adapter's snapshot,
/// so every later read of this thread, Keeper's own close checks too, sees exactly this text.
pub(super) fn read(py: &Python, adapter: &Object<'_>) -> Result<Option<Document>> {
    let manager = py
        .module("plangraph.keeper.timing")?
        .method("outside_request_lock", &[])?;
    within(py, &manager, || {
        // The strict read is the one the snapshot keeps.
        let strict = adapter.attr("_rows_strict")?;
        if strict.call_preserving_error(&[], || Ok(()))?.is_none() {
            for (class, why) in [
                (
                    "DecisionsFetchFailed",
                    "evidence_unverified: decisions origin/main fetch failed",
                ),
                (
                    "DecisionsOriginUnreadable",
                    "evidence_unverified: decisions origin/main log is unreadable",
                ),
            ] {
                let module = "plangraph.keeper.evidence_decisions";
                if py.take_instance(module, class)?.is_some() {
                    return Ok(Some(Err(why)));
                }
            }
            return Ok(None);
        }
        let document = adapter.attr("_document")?;
        let Some(text) = document.call_preserving_error(&[], || Ok(()))? else {
            return Ok(None);
        };
        Ok(Some(Ok(py.decode(&text)?)))
    })
}

/// The one row of this decision as Keeper's own parser finds it, or why there is none: an example
/// in a code block is no row, and a padded number names the same decision.
pub(super) fn row(
    py: &Python,
    text: &str,
    decision: &str,
) -> Result<std::result::Result<String, String>> {
    let decisions = py.module("plangraph.keeper.evidence_decisions")?;
    let canonical = decisions
        .attr("DecisionsAdapter")?
        .method("_canonical", &[&py.text(decision)?])?;
    let rows = decisions.method("parse_rows", &[&py.text(text)?])?;
    let mut found: Option<Vec<String>> = rows.method("get", &[&canonical])?.decode_json()?;
    Ok(match found.as_deref_mut() {
        Some([row]) => Ok(std::mem::take(row)),
        _ => Err("evidence_unverified: decision row missing or duplicated on origin/main".into()),
    })
}

/// The decision cell of the unique row, when a router wrote it and it closes this item by a bare
/// token.
pub(super) fn protected_row(
    py: &Python,
    text: &str,
    entry: &Held,
) -> Result<std::result::Result<String, String>> {
    let row = match row(py, text, &entry.decision)? {
        Ok(row) => row,
        Err(why) => return Ok(Err(why)),
    };
    let decisions = py.module("plangraph.keeper.evidence_decisions")?;
    let cell = decisions.method("_decision_cell", &[&py.text(&row)?])?;
    let scope: Value = decisions
        .method("close_commit_scope", &[&cell])?
        .decode_json()?;
    let router = row
        .split('|')
        .nth(4)
        .map(str::to_lowercase)
        .is_some_and(|by| {
            by.contains("router")
                || by.match_indices("routing-").any(|(at, prefix)| {
                    by[at + prefix.len()..].starts_with(|c: char| c.is_ascii_digit())
                })
        });
    if !router || scope.get(&entry.key) != Some(&Value::Null) {
        return Ok(Err(format!(
            "evidence_unverified: row {} on origin/main is no router row with a bare Closes token for it",
            entry.decision
        )));
    }
    Ok(Ok(cell.decode_json()?))
}

/// Refuse an added note edit whose item changed; every other op runs as Keeper wrote it.
unsafe extern "C" fn run_op(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if BOUND.with(|all| all.borrow().is_empty()) {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let (store, op) = (args.tuple_at(0)?, args.tuple_at(2)?);
        if !says(py, &field(py, &op, "op")?, "edit")? {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let key = text(py, &field(py, &op, "key")?)?;
        let fields = field(py, &op, "fields")?;
        let note = text(py, &field(py, &fields, "note")?)?;
        let changed = BOUND.with(|all| -> Result<Option<Option<String>>> {
            match all.borrow().iter().find(|bound| {
                key.as_deref() == Some(bound.key.as_str())
                    && note.as_deref() == Some(bound.note.as_str())
            }) {
                Some(bound) => note_changed(py, &store, bound),
                None => Ok(Some(None)),
            }
        })?;
        match changed {
            Some(None) => original.forward_preserving_error(&args, || Ok(())),
            Some(Some(why)) => refuse(py, &why),
            None => Ok(None), // the read failed: its own exception reaches the caller
        }
    })
}

/// `None` when the item could not be read, else the refusal for a note that changed.
fn note_changed(py: &Python, store: &Object<'_>, bound: &Bound) -> Result<Option<Option<String>>> {
    let key = py.text(&bound.key)?;
    let Some(item) = store
        .attr("_item")?
        .call_preserving_error(&[&key], || Ok(()))?
    else {
        return Ok(None);
    };
    let note = text(py, &field(py, &item, "note")?)?.unwrap_or_default();
    Ok(Some((note != bound.expected).then(|| {
        format!(
            "{}: the note changed while the close was prepared",
            bound.key
        )
    })))
}

/// Raise Keeper's own refusal, so that the batch rolls back.
fn refuse<'py>(py: &'py Python, why: &str) -> Result<Option<Object<'py>>> {
    let errors = py.module("plangraph.keeper.errors")?;
    let refusal = errors.method("Refused", &[&py.text("conflict")?, &py.text(why)?])?;
    let refusals = py
        .module("builtins")?
        .method("list", &[&py.arguments(&[&refusal])?])?;
    py.module("plangraph.keeper.store_ops")?
        .attr("_raise_refusals")?
        .call_preserving_error(&[&refusals], || Ok(()))
}
