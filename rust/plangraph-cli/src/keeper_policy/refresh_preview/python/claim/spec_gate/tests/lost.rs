//! A database connection lost under the gate keeps its type.
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyList, PyTuple},
};

/// A connection lost under the judging or under the record keeps its type, which the Keeper's
/// handler answers with 503. `HAND` is open and main is unreadable.
pub(super) fn lost_connection(fixture: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = fixture.py();
    let demo = fixture
        .get_item("settings")?
        .get_item("repos")?
        .get_item("demo")?;
    demo.set_item("spec_gate", "refuse")?;
    let store = fixture.get_item("store")?;
    let lost = py
        .import("plangraph.keeper.errors")?
        .call_method0("ConnectionLost")?;
    let mock = py.import("unittest.mock")?.getattr("Mock")?;
    // The claim reads the item first; the gate's own read is the second.
    let row = store.call_method1("_item", ("demo:HAND",))?;
    let reads = PyList::new(py, [row, lost.clone()])?.into_any();
    let kwargs = PyDict::new(py);
    kwargs.set_item("side_effect", reads)?;
    // Only the gate's own record loses the connection: a swallowed error would be audited as
    // the claim's refusal and show as such.
    let audit = store.getattr("_audit")?.unbind();
    let lost = lost.unbind();
    let dying = PyCFunction::new_closure(
        py,
        None,
        None,
        move |args: &Bound<'_, PyTuple>,
              named: Option<&Bound<'_, PyDict>>|
              -> PyResult<Py<PyAny>> {
            if args.get_item(1)?.extract::<String>()? == "spec_gate" {
                return Err(PyErr::from_value(lost.bind(args.py()).clone()));
            }
            audit.call(args.py(), args, named)
        },
    )?
    .into_any();
    for (name, effect) in [("_item", mock.call((), Some(&kwargs))?), ("_audit", dying)] {
        store.setattr(name, effect)?;
        let error = store
            .call_method1("claim", (fixture.get_item("lead")?, "demo:HAND"))
            .unwrap_err();
        assert_eq!(error.get_type(py).name()?, "ConnectionLost", "{name}");
        store.delattr(name)?;
    }
    Ok(())
}
