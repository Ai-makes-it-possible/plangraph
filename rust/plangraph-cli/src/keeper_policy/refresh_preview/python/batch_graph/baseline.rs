//! Reuse the existing validator's problems for the verified pre-batch snapshot.
use super::{active, connection::BatchConnection, request, wrap, Interpreter};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyTuple},
};
use std::{cell::RefCell, time::Instant};

pub(super) type Validated = (Py<PyAny>, Py<PyAny>);

thread_local! {
    static FINAL: RefCell<Option<Validation>> = const { RefCell::new(None) };
}

struct Validation {
    store: usize,
    before: Option<Validated>,
    after: Option<Py<PyAny>>,
    problems: Option<Py<PyAny>>,
}

/// Only Keeper's final batch check may reuse the validation of its own before graph.
pub(super) fn install(interpreter: &Interpreter, store: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = store.py();
    let views = py.import("plangraph.views")?;
    let original = views.getattr("validate")?.unbind();
    let validate = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let py = args.py();
        if args.len() != 1 || kwargs.is_some_and(|kwargs| !kwargs.is_empty()) {
            return original.bind(py).call(args, kwargs).map(Bound::unbind);
        }
        let items = args.get_item(0)?;
        let cached = FINAL.with(|scope| {
            let scope = scope.borrow();
            let scope = scope.as_ref()?;
            if let Some((before, problems)) = &scope.before {
                if before.bind(py).is(&items) {
                    return Some(problems.clone_ref(py));
                }
            }
            scope
                .after
                .as_ref()
                .filter(|after| after.bind(py).is(&items))?;
            scope
                .problems
                .as_ref()
                .map(|problems| problems.clone_ref(py))
        });
        if let Some(problems) = cached {
            return py
                .import("copy")?
                .call_method1("deepcopy", (problems,))
                .map(Bound::unbind);
        }
        let problems = original.bind(py).call(args, kwargs)?;
        FINAL.with(|scope| {
            if let Some(scope) = scope.borrow_mut().as_mut() {
                if scope
                    .after
                    .as_ref()
                    .is_some_and(|after| after.bind(py).is(&items))
                {
                    scope.problems = Some(problems.clone().unbind());
                }
            }
        });
        Ok(problems.unbind())
    })?;
    views.setattr("validate", validate)?;
    wrap(interpreter, store, "_final_validation", final_validation)
}

/// Reuse baseline validation only when the before list is the verified one.
fn final_validation(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let store = args.get_item(0)?;
    let saved = active(&store)
        .filter(|batch| batch.in_transaction())
        .map(|batch| Validation {
            store: store.as_ptr() as usize,
            before: batch.baseline(args.py()),
            after: None,
            problems: None,
        });
    let previous = FINAL.replace(saved);
    let started = Instant::now();
    let result = original.call(args, kwargs);
    request::note(
        args.py(),
        "_batch_final_ms",
        started.elapsed().as_millis() as usize,
    );
    FINAL.replace(previous);
    result.map(Bound::unbind)
}

/// Share a single final list between the existing validation and strict diagnostics.
pub(super) fn after_items(
    store: &Bound<'_, PyAny>,
    batch: &BatchConnection,
) -> PyResult<Option<Py<PyAny>>> {
    let found = FINAL.with(|scope| {
        scope
            .borrow()
            .as_ref()
            .filter(|scope| scope.store == store.as_ptr() as usize)
            .map(|scope| {
                scope
                    .after
                    .as_ref()
                    .map(|after| after.clone_ref(store.py()))
            })
    });
    match found {
        None => Ok(None),
        Some(Some(rows)) => Ok(Some(rows)),
        Some(None) => {
            let rows = batch.final_items(store)?;
            FINAL.with(|scope| {
                if let Some(scope) = scope.borrow_mut().as_mut() {
                    scope.after = Some(rows.clone_ref(store.py()));
                }
            });
            Ok(Some(rows))
        }
    }
}
