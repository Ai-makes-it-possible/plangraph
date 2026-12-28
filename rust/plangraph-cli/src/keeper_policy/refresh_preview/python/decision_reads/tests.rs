//! Order the writer's disconnect at the boundaries of a moved-head attempt.
use super::{begin, install, leave, scoped, SCOPE};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
use pyo3::{prelude::*, types::PyCFunction};
use std::{
    cell::Cell,
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Loss {
    Rollback,
    Return,
    NextStatement,
    None,
}

/// A rollback that discovers the broken socket preserves its connection loss.
#[test]
fn moved_head_writer_lost_at_rollback() {
    exercise("moved_head_writer_lost_at_rollback", Loss::Rollback);
}

/// Discarding the writer during unwind cannot authorize a replay on its replacement.
#[test]
fn moved_head_writer_lost_at_return() {
    exercise("moved_head_writer_lost_at_return", Loss::Return);
}

/// The first statement after rollback must surface a latent loss before fetching.
#[test]
fn moved_head_writer_lost_at_next_statement() {
    exercise(
        "moved_head_writer_lost_at_next_statement",
        Loss::NextStatement,
    );
}

/// A successful unwind on a live writer still permits a fresh decisions read.
#[test]
fn moved_head_writer_stays_live() {
    exercise("moved_head_writer_stays_live", Loss::None);
}

/// Use the real Store unwind and PostgreSQL error classification in an isolated interpreter.
fn exercise(name: &str, loss: Loss) {
    let Some(interpreter) = interpreter_for(module_path!(), name) else {
        return;
    };
    Python::attach(|py| {
        let fixture = Fixture::new(py, loss).unwrap();
        let config = interpreter
            .module("types")
            .unwrap()
            .method("SimpleNamespace", &[])
            .unwrap();
        config.set("_data", &interpreter.dict().unwrap()).unwrap();
        install(&interpreter, &config).unwrap();
        let verb = interpreter.text("apply_ops").unwrap();
        let body = interpreter
            .json(&serde_json::json!({"ops":[{"op":"close_on_decision"}]}))
            .unwrap();
        // Both bindings use this interpreter and the caller keeps the handler alive.
        let raw = fixture.handler.as_ptr().cast();
        unsafe { (interpreter.0.incref)(raw) };
        let handler = interpreter.object(raw, "request fixture").unwrap();
        begin(&interpreter, &handler, &verb, &body).unwrap();
        let reply = fixture.handler.call_method0("_write");
        leave(&interpreter, &handler).unwrap();
        SCOPE.set(None);
        if loss == Loss::None {
            assert_eq!(reply.unwrap().extract::<String>().unwrap(), "retried");
            assert_eq!(
                *fixture.git.lock().unwrap(),
                ["fetch", "ls-remote", "fetch"]
            );
        } else {
            assert_eq!(
                *fixture.git.lock().unwrap(),
                ["fetch", "ls-remote"],
                "{loss:?}"
            );
            let error = reply.unwrap_err();
            assert_eq!(error.get_type(py).name().unwrap(), "ConnectionLost");
            assert_eq!(
                error
                    .value(py)
                    .getattr("phase")
                    .unwrap()
                    .extract::<String>()
                    .unwrap(),
                "statement"
            );
        }
    });
}

struct Fixture<'py> {
    handler: Bound<'py, PyAny>,
    git: Arc<Mutex<Vec<&'static str>>>,
}

impl<'py> Fixture<'py> {
    /// Use one fixture handler class and replace its original verb before installing the hooks.
    fn new(py: Python<'py>, loss: Loss) -> PyResult<Self> {
        let namespace = py.import("types")?.getattr("SimpleNamespace")?;
        let raw = namespace.call0()?;
        let store = Self::store(py, &raw, loss)?;
        let git = Arc::new(Mutex::new(Vec::new()));
        let adapter = Self::adapter(py, &git)?;
        store.setattr("_adapter", returning(py, &adapter)?)?;
        let server = namespace.call0()?;
        server.setattr("store", &store)?;
        server.setattr("lock", py.None())?;
        let api = py.import("plangraph.keeper.api")?;
        let class = api.getattr("KeeperHandler")?;
        let handler = class.call_method1("__new__", (&class,))?;
        handler.setattr("server", server)?;
        let write = Self::write(py, store.unbind(), loss)?;
        class.setattr(
            "_write",
            py.import("functools")?
                .call_method1("partialmethod", (write,))?,
        )?;
        Ok(Self { handler, git })
    }

    /// End the session at rollback or defer the error until the first subsequent SQL.
    fn store(py: Python<'py>, raw: &Bound<'py, PyAny>, loss: Loss) -> PyResult<Bound<'py, PyAny>> {
        let namespace = py.import("types")?.getattr("SimpleNamespace")?;
        let raw_handle = raw.clone().unbind();
        raw.setattr(
            "execute",
            PyCFunction::new_closure(py, None, None, move |args, _| {
                if loss == Loss::Rollback && args.get_item(0)?.extract::<String>()? == "ROLLBACK" {
                    raw_handle.bind(args.py()).setattr("broken", true)?;
                    return Err(pyo3::exceptions::PyOSError::new_err(
                        "fixture disconnect at rollback",
                    ));
                }
                Ok(args.py().None())
            })?,
        )?;
        let cursor = namespace.call0()?;
        let raw_handle = raw.clone().unbind();
        cursor.setattr(
            "execute",
            PyCFunction::new_closure(py, None, None, move |args, _| {
                assert_eq!(args.get_item(0)?.extract::<String>()?, "SELECT 1");
                if loss == Loss::NextStatement {
                    raw_handle.bind(args.py()).setattr("broken", true)?;
                    return Err(pyo3::exceptions::PyOSError::new_err(
                        "fixture disconnect on next SQL",
                    ));
                }
                Ok(args.py().None())
            })?,
        )?;
        cursor.setattr("description", py.None())?;
        cursor.setattr("rowcount", 1)?;
        let cursor = py
            .import("contextlib")?
            .call_method1("nullcontext", (cursor,))?;
        raw.setattr("cursor", returning(py, &cursor)?)?;
        let conn = py
            .import("plangraph.keeper.db_pg")?
            .call_method1("PgConnection", (raw, "fixture"))?;
        py.import("plangraph.keeper.store")?
            .call_method1("Store", (conn,))
    }

    /// Record only this handler's Git steps and give its commit guard a different head.
    fn adapter(
        py: Python<'py>,
        git: &Arc<Mutex<Vec<&'static str>>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let namespace = py.import("types")?.getattr("SimpleNamespace")?;
        let adapter = namespace.call0()?;
        adapter.setattr("_from_origin", true)?;
        adapter.setattr(
            "_path",
            py.import("pathlib")?
                .call_method1("Path", ("DECISIONS.md",))?,
        )?;
        let snapshot = py.import("contextlib")?.call_method0("nullcontext")?;
        adapter.setattr("snapshot", returning(py, &snapshot)?)?;
        py.import("plangraph.keeper.evidence_decisions")?.setattr(
            "_origin_git_env",
            returning(py, &pyo3::types::PyDict::new(py).into_any())?,
        )?;
        let fetch = Arc::clone(git);
        adapter.setattr(
            "_rows_strict",
            PyCFunction::new_closure(py, None, None, move |args, _| {
                fetch.lock().unwrap().push("fetch");
                scoped(|scope| scope.head = Some("old".to_owned()));
                Ok::<_, PyErr>(args.py().None())
            })?,
        )?;
        let probe = Arc::clone(git);
        py.import("subprocess")?.setattr(
            "run",
            PyCFunction::new_closure(py, None, None, move |args, _| {
                assert_eq!(
                    args.get_item(0)?.get_item(3)?.extract::<String>()?,
                    "ls-remote"
                );
                probe.lock().unwrap().push("ls-remote");
                let py = args.py();
                let result = py.import("types")?.call_method0("SimpleNamespace")?;
                result.setattr(
                    "stdout",
                    pyo3::types::PyBytes::new(py, b"new\trefs/heads/main\n"),
                )?;
                Ok::<_, PyErr>(result.unbind())
            })?,
        )?;
        Ok(adapter)
    }

    /// Run one transaction and place the return-time loss after its rollback has finished.
    fn write(py: Python<'py>, store: Py<PyAny>, loss: Loss) -> PyResult<Bound<'py, PyCFunction>> {
        let attempts = Cell::new(0);
        PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            let store = store.bind(py);
            let attempt = attempts.replace(attempts.get() + 1);
            if attempt != 0 {
                if loss == Loss::NextStatement {
                    store
                        .getattr("conn")?
                        .call_method1("execute", ("SELECT 1",))?;
                }
                return Ok(pyo3::types::PyString::new(py, "retried")
                    .into_any()
                    .unbind());
            }
            let body = PyCFunction::new_closure(py, None, None, |args, _| {
                scoped(|scope| scope.used = true);
                Ok::<_, PyErr>(args.py().None())
            })?;
            let result = store.call_method0("_write")?.call1((body,))?.call0();
            if loss == Loss::Return {
                let old = store.getattr("conn")?;
                old.getattr("_raw")?.setattr("closed", true)?;
                let raw = py.import("types")?.call_method0("SimpleNamespace")?;
                let new = py
                    .import("plangraph.keeper.db_pg")?
                    .call_method1("PgConnection", (raw, "fixture"))?;
                store.setattr("conn", new)?;
            }
            result.map(Bound::unbind)
        })
    }
}

/// Return a fixture object from a callback, ignoring its arguments.
fn returning<'py>(py: Python<'py>, value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyCFunction>> {
    let value = value.clone().unbind();
    PyCFunction::new_closure(py, None, None, move |args, _| {
        Ok::<_, PyErr>(value.clone_ref(args.py()))
    })
}
