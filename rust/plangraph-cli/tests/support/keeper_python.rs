use pyo3::{prelude::*, types::PyList};
use std::sync::Mutex;

static INTERPRETER: Mutex<()> = Mutex::new(());
const POLICY: &str = "PG_KEEPER_POLICY_BIN";

struct Scope<'py> {
    path: Bound<'py, PyList>,
    env: Bound<'py, PyAny>,
    previous: Option<Bound<'py, PyAny>>,
}

impl Drop for Scope<'_> {
    fn drop(&mut self) {
        self.path.del_item(0).expect("restore Python import path");
        let restored = match &self.previous {
            Some(previous) => self.env.set_item(POLICY, previous),
            None => self.env.del_item(POLICY),
        };
        restored.expect("restore Keeper policy executable");
    }
}

/// Point Keeper's Python adapter at this checkout and this test's built binary.
pub fn with_policy(test: impl FnOnce(Python<'_>) -> PyResult<()>) {
    let _guard = INTERPRETER.lock().unwrap_or_else(|e| e.into_inner());
    Python::attach(|py| {
        let path = py
            .import("sys")
            .unwrap()
            .getattr("path")
            .unwrap()
            .cast_into::<PyList>()
            .unwrap();
        let env = py.import("os").unwrap().getattr("environ").unwrap();
        let previous = env.get_item(POLICY).ok();
        env.set_item(POLICY, env!("CARGO_BIN_EXE_plangraph"))
            .unwrap();
        path.insert(0, concat!(env!("CARGO_MANIFEST_DIR"), "/../../src"))
            .unwrap();
        let _scope = Scope {
            path,
            env,
            previous,
        };
        if let Err(error) = test(py) {
            error.print(py);
            panic!("Keeper Python adapter failed");
        }
    });
}
