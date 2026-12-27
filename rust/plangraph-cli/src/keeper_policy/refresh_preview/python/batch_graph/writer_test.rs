//! Exercise the native class hook with a PostgreSQL connection and a stub transport.
use super::{request, BatchConnection, ACTIVE};
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, start_daemon_without_serving,
};
use pyo3::{prelude::*, types::PyCFunction};
use std::sync::{Arc, Mutex};

/// The real PgConnection class hook rewrites SQL before sending it to its transport.
#[test]
fn raw_writer_hook_sends_rewritten_update_to_adapter() {
    let Some(native) = interpreter_for(
        module_path!(),
        "raw_writer_hook_sends_rewritten_update_to_adapter",
    ) else {
        return;
    };
    start_daemon_without_serving(&native);
    Python::attach(|py| -> PyResult<()> {
        let postgres = py.import("plangraph.keeper.db_pg")?;
        let raw = postgres
            .getattr("PgConnection")?
            .call1((py.None(), "fixture"))?;
        let cursor = postgres.getattr("PgCursor")?.unbind();
        let control = PyCFunction::new_closure(py, None, None, move |args, _| {
            cursor
                .bind(args.py())
                .call1((Vec::<String>::new(), 0))
                .map(Bound::unbind)
        })?;
        raw.setattr("_control", control)?;
        let cursor = postgres.getattr("PgCursor")?.unbind();
        let lock = py.import("threading")?.call_method0("RLock")?;
        let held = lock.clone().unbind();
        let statements = Arc::new(Mutex::new(Vec::<String>::new()));
        let executed = Arc::clone(&statements);
        let run = PyCFunction::new_closure(py, None, None, move |args, _| {
            assert!(held
                .bind(args.py())
                .call_method0("_is_owned")?
                .is_truthy()?);
            executed.lock().unwrap().push(args.get_item(0)?.extract()?);
            cursor
                .bind(args.py())
                .call1(([("demo:ROOT",)], 1))
                .map(Bound::unbind)
        })?;
        raw.setattr("_run", run)?;
        let store = py
            .import("plangraph.keeper.store")?
            .getattr("Store")?
            .call1((&raw,))?;
        let adapter = Arc::new(BatchConnection::new(raw.clone().unbind(), None));
        let previous = ACTIVE.replace(Some((store.as_ptr() as usize, adapter)));
        let result = request::in_context(&lock, |_| {
            raw.call_method1("execute", ("BEGIN IMMEDIATE",))?;
            raw.call_method1(
                "execute",
                ("UPDATE items SET priority=? WHERE key=?", (1, "demo:ROOT")),
            )
        });
        ACTIVE.replace(previous);
        result?;
        assert_eq!(
            *statements.lock().unwrap(),
            ["UPDATE items SET priority=? WHERE key=? RETURNING key"]
        );
        Ok(())
    })
    .unwrap();
}
