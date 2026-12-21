//! CPython stable-ABI extension for Keeper replay and terminal state.

mod fold;
mod lock;
mod registry;

use pyo3::{
    exceptions::PyTypeError,
    ffi,
    impl_::{
        pymodule::{ModuleDef, ModuleInitializer},
        trampoline,
    },
    prelude::*,
    types::{PyCFunction, PyDict, PyFrozenSet, PyTuple},
};

use registry::{Replay, EVENTS};

#[cfg(test)]
mod tests;

// The name and initializer have static storage for CPython's module definition.
static MODULE: ModuleDef = unsafe {
    ModuleDef::new(
        c"_state",
        c"Native Keeper state replay and terminal guard.",
        ModuleInitializer(register),
    )
};

/// Initialize the Keeper stable-ABI extension when loaded by CPython.
///
/// # Safety
///
/// Called by CPython on a thread attached to its interpreter.
#[no_mangle]
pub unsafe extern "C" fn PyInit__state() -> *mut ffi::PyObject {
    // PyO3 converts errors to a Python exception and contains Rust panics.
    unsafe { trampoline::module_init(|py| MODULE.make_module(py, true)) }
}

/// Export the replay and lock calls together with their registry views.
fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    module.add(
        "fold",
        PyCFunction::new_closure(py, Some(c"fold"), None, |args, kwargs| {
            positional(args, kwargs, "fold", 1, 2)?;
            let unknown = if args.len() == 2 {
                args.get_item(1)?
            } else {
                args.py().None().into_bound(args.py())
            };
            fold::fold(&args.get_item(0)?, &unknown).map(Bound::unbind)
        })?,
    )?;
    module.add(
        "assert_unlocked",
        PyCFunction::new_closure(py, Some(c"assert_unlocked"), None, |args, kwargs| {
            positional(args, kwargs, "assert_unlocked", 2, 2)?;
            lock::assert_unlocked(&args.get_item(0)?, &args.get_item(1)?)
        })?,
    )?;
    module.add(
        "EVENT_TYPES",
        PyTuple::new(py, EVENTS.iter().map(|(name, _)| *name))?,
    )?;
    module.add(
        "STATE_EVENT_TYPES",
        PyFrozenSet::new(
            py,
            EVENTS
                .iter()
                .filter_map(|(name, kind)| matches!(kind, Replay::Lifecycle(_)).then_some(name)),
        )?,
    )?;
    module.add(
        "INERT_EVENT_TYPES",
        PyFrozenSet::new(
            py,
            EVENTS
                .iter()
                .filter_map(|(name, kind)| (*kind == Replay::Inert).then_some(name)),
        )?,
    )?;
    Ok(())
}

/// Validate the internal bridge's positional arguments before looking them up.
fn positional(
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
    name: &str,
    minimum: usize,
    maximum: usize,
) -> PyResult<()> {
    if kwargs.is_some_and(|values| !values.is_empty()) || !(minimum..=maximum).contains(&args.len())
    {
        return Err(PyTypeError::new_err(format!(
            "{name} expects {minimum}..={maximum} positional arguments"
        )));
    }
    Ok(())
}
