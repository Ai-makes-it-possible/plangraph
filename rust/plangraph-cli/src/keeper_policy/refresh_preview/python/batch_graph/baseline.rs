//! Reuse the existing validator's problems for the verified pre-batch snapshot.
use super::{active, wrap, Interpreter};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyTuple},
};
use std::cell::RefCell;

pub(super) type Validated = (Py<PyAny>, Py<PyAny>);

thread_local! {
    static BASELINE: RefCell<Option<Validated>> = const { RefCell::new(None) };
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
        let cached = BASELINE.with(|scope| {
            scope.borrow().as_ref().and_then(|(before, problems)| {
                before.bind(py).is(&items).then(|| problems.clone_ref(py))
            })
        });
        if let Some(problems) = cached {
            return py
                .import("copy")?
                .call_method1("deepcopy", (problems,))
                .map(Bound::unbind);
        }
        original.bind(py).call(args, kwargs).map(Bound::unbind)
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
    let saved = active(&args.get_item(0)?).and_then(|batch| batch.baseline(args.py()));
    let previous = BASELINE.replace(saved);
    let result = original.call(args, kwargs);
    BASELINE.replace(previous);
    result.map(Bound::unbind)
}
