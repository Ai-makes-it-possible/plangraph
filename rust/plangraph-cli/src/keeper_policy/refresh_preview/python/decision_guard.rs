//! Read the protected decision row once per batch, and check inside Keeper's write transaction that
//! the row and the item's note are still the ones the close was prepared from.
use super::super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use pg_worker_core::host_command::capture;
use serde_json::Value;
use std::{cell::RefCell, process::Command, ptr, time::Duration};

static GUARD: MethodDef = method(c"native_guard_decision_op", run_op);
/// The fetch may take as long as Keeper's own decision close allows it.
const FETCH: Duration = Duration::from_secs(60);
const READ: Duration = Duration::from_secs(30);

impl Python {
    /// Take a pending refusal's text. Any other error, a lost database connection for example, stays
    /// pending and reaches the caller as itself.
    pub(super) fn take_refusal(&self) -> Result<Option<String>> {
        let (mut kind, mut value, mut traceback) =
            (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        unsafe {
            (self.0.fetch_error)(&mut kind, &mut value, &mut traceback);
            (self.0.normalize_error)(&mut kind, &mut value, &mut traceback);
        }
        let refused = self.module("plangraph.keeper.errors")?.attr("Refused")?;
        let error = self.object(value, "exception")?;
        let builtins = self.module("builtins")?;
        if !builtins
            .method("isinstance", &[&error, &refused])?
            .truth()?
        {
            std::mem::forget(error); // the restored exception keeps this reference
            unsafe { (self.0.restore_error)(kind, value, traceback) };
            return Ok(None);
        }
        let text = self.decode(&builtins.method("str", &[&error])?)?;
        for object in [kind, traceback] {
            if !object.is_null() {
                unsafe { (self.0.decref)(object) };
            }
        }
        Ok(Some(text))
    }
}

/// What one added close was prepared from.
pub(super) struct Bound {
    pub(super) key: String,
    /// The note that the added edit writes.
    pub(super) note: String,
    /// The note the item holds when that edit runs.
    pub(super) expected: String,
    pub(super) decision: Decision,
}

/// One row of the protected decision log.
#[derive(Clone)]
pub(super) struct Decision {
    pub(super) id: String,
    pub(super) repo: String,
    pub(super) log: String,
    pub(super) row: String,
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

fn git(repo: &str, args: &[&str], time: Duration) -> Option<String> {
    let mut command = Command::new("git");
    command.args(["-C", repo]).args(args);
    let output = capture(&mut command, time).ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).ok())
        .flatten()
}

/// One fetch serves every held item of the batch, so a slow remote costs one time limit.
pub(super) fn fetch(repo: &str) -> bool {
    git(repo, &["fetch", "origin", "main"], FETCH).is_some()
}

/// The one row of this decision on the fetched `origin/main`, or why there is none.
pub(super) fn row(repo: &str, log: &str, decision: &str) -> std::result::Result<String, String> {
    let unreadable = || "evidence_unverified: decisions origin/main log is unreadable".to_owned();
    let sha = git(repo, &["rev-parse", "origin/main^{commit}"], READ).ok_or_else(unreadable)?;
    let text =
        git(repo, &["show", &format!("{}:{log}", sha.trim())], READ).ok_or_else(unreadable)?;
    let start = format!("| {decision} |");
    let mut rows = text.lines().filter(|line| line.starts_with(&start));
    match (rows.next(), rows.next()) {
        (Some(row), None) => Ok(row.to_owned()),
        _ => Err("evidence_unverified: decision row missing or duplicated on origin/main".into()),
    }
}

/// Refuse an added op whose facts changed; every other op runs as Keeper wrote it.
unsafe extern "C" fn run_op(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if BOUND.with(|all| all.borrow().is_empty()) {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let (store, op) = (args.tuple_at(0)?, args.tuple_at(2)?);
        let op: Value = op.decode_json()?;
        let changed = BOUND.with(|all| -> Result<Option<Option<String>>> {
            let all = all.borrow();
            let Some(bound) = all.iter().find(|bound| op["key"] == bound.key.as_str()) else {
                return Ok(Some(None));
            };
            if op["op"] == "edit" && op["fields"]["note"] == bound.note.as_str() {
                return note_changed(py, &store, bound);
            }
            let moved = op["op"] == "close_on_decision" && {
                let decision = &bound.decision;
                py.native(|| row(&decision.repo, &decision.log, &decision.id))
                    .ok()
                    .as_ref()
                    != Some(&decision.row)
            };
            Ok(Some(moved.then(|| {
                format!(
                    "{}: the protected decision row changed while the close was prepared",
                    bound.key
                )
            })))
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
    let item: Value = item.decode_json()?;
    Ok(Some(
        (item["note"].as_str().unwrap_or_default() != bound.expected).then(|| {
            format!(
                "{}: the note changed while the close was prepared",
                bound.key
            )
        }),
    ))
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
