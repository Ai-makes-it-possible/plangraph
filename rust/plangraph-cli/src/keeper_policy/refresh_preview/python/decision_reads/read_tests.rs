//! Exercise the read/write boundary through the actual adapter and request hooks.
use super::install;
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
use pyo3::{prelude::*, types::PyCFunction};
use std::{sync::mpsc, thread, time::Duration};

#[test]
fn a_decision_read_does_not_fetch_on_the_request_thread() {
    let name = "a_decision_read_does_not_fetch_on_the_request_thread";
    let Some(interpreter) = interpreter_for(module_path!(), name) else {
        return;
    };
    Python::attach(|py| -> PyResult<()> {
        let adapter = py.import("plangraph.keeper.evidence_decisions")?.getattr("DecisionsAdapter")?;
        let kwargs = pyo3::types::PyDict::new(py);
        kwargs.set_item("from_origin", true)?;
        let decisions = adapter.call(("DECISIONS.md",), Some(&kwargs))?.unbind();
        let evidence = py.import("plangraph.keeper.evidence_decisions")?;
        evidence.setattr("_origin_git_env", PyCFunction::new_closure(py,None,None,|args,_| {
            Ok::<_, PyErr>(pyo3::types::PyDict::new(args.py()).unbind())
        })?)?;
        let book = evidence.getattr("decision_book")?.unbind();
        let handler = py.import("plangraph.keeper.api")?.getattr("KeeperHandler")?;
        let read = PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            book.bind(py).call1((decisions.bind(py),)).map(|book| book.unbind())
        })?;
        handler.setattr("_handle", py.import("functools")?.call_method1("partialmethod", (read,))?)?;

        let reader = thread::current().id();
        let (send, receive) = mpsc::channel();
        let run = PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            let operation: String = args.get_item(0)?.get_item(3)?.extract()?;
            let directory: String = args.get_item(0)?.get_item(2)?.extract()?;
            let root = format!("{directory}\n");
            let text = match operation.as_str() {
                "rev-parse" if args.get_item(0)?.get_item(4)?.extract::<String>()? == "--verify" => {
                    b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n"
                }
                "rev-parse" => root.as_bytes(),
                "fetch" => {
                    send.send(thread::current().id()).unwrap();
                    b"= aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa refs/remotes/origin/main\n"
                }
                "cat-file" => b"| D-1 | demo | Fixture decision |\n",
                other => panic!("unexpected git command {other}"),
            };
            let reply = py.import("types")?.call_method0("SimpleNamespace")?;
            reply.setattr("stdout", pyo3::types::PyBytes::new(py, text))?;
            Ok::<_, PyErr>(reply.unbind())
        })?;
        py.import("subprocess")?.setattr("run", run)?;
        let request = handler.call_method1("__new__", (&handler,))?;
        request.setattr("path", "/v1/ready")?;
        let unpatched = request.call_method1("_handle", ("GET",))?;
        assert!(unpatched.get_item("rows")?.contains("D-1")?);
        assert_eq!(receive.try_recv().unwrap(), reader);

        let config = interpreter.module("types").unwrap().method("SimpleNamespace", &[]).unwrap();
        config.set("_data", &interpreter.dict().unwrap()).unwrap();
        install(&interpreter, &config).unwrap();

        let first = request.call_method1("_handle", ("GET",))?;
        assert!(first.get_item("rows")?.contains("D-1")?);
        let (fetching, receive) = py.detach(move || {
            (receive.recv_timeout(Duration::from_secs(5)).unwrap(), receive)
        });
        assert_ne!(fetching, reader);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let head = request.call_method1("_handle", ("GET",))?;
            if head.get_item("rows")?.contains("D-1")? {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "the refreshed decisions never became readable");
            py.detach(|| thread::sleep(Duration::from_millis(5)));
        }
        assert!(receive.try_recv().is_err(), "reads started a second fetch");
        let post = request.call_method1("_handle", ("POST",))?;
        assert!(post.get_item("rows")?.contains("D-1")?);
        assert_eq!(receive.try_recv().unwrap(), reader);
        Ok(())
    }).unwrap();
}
