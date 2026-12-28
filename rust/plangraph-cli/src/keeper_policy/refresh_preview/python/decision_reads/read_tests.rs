//! Exercise the read/write boundary through the actual adapter and request hooks.
use super::{state_at, State, CACHE, REFRESH_INTERVAL, STATE};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
use pyo3::{exceptions::PyRuntimeError, prelude::*, types::PyCFunction};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const TRACKING: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FIRST: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SECOND: &str = "cccccccccccccccccccccccccccccccccccccccc";

/// Collect the headers sent by the installed end_headers hook and the parsed decisions.
fn read<'py>(
    request: &Bound<'py, PyAny>,
    method: &str,
) -> PyResult<(Bound<'py, PyAny>, HashMap<String, String>)> {
    let send = request.getattr("send_header")?;
    send.call_method0("reset_mock")?;
    let book = request.call_method1("_handle", (method,))?;
    let headers = send
        .getattr("call_args_list")?
        .try_iter()?
        .map(|call| call?.get_item(0)?.extract())
        .collect::<PyResult<_>>()?;
    Ok((book.get_item("rows")?, headers))
}

/// Wait for the background work to publish before issuing the next GET.
fn wait_for_refresh(py: Python<'_>, state: &Mutex<State>) {
    py.detach(|| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while state.lock().unwrap().view.refreshing {
            assert!(
                Instant::now() < deadline,
                "the decision refresh did not finish"
            );
            thread::sleep(Duration::from_millis(5));
        }
    });
}

/// Age the last successful look to the next refresh deadline without sleeping.
fn expire_refresh(state: &Mutex<State>) {
    let mut state = state.lock().unwrap();
    let now = Instant::now();
    state.view.last_success = Some(now - REFRESH_INTERVAL);
    state.next_attempt = Some(now);
}

/// The status and commit headers must describe the same pinned decision text.
fn reported_age(headers: &HashMap<String, String>, status: &str, commit: &str) -> u64 {
    assert_eq!(headers["Keeper-Decisions-Commit"], commit);
    let value = &headers["Keeper-Decisions-Status"];
    value
        .strip_prefix(&format!("{status}; commit={commit}; origin_age_seconds="))
        .unwrap_or_else(|| panic!("unexpected decision status: {value}"))
        .parse()
        .unwrap()
}

/// GETs report the age of the origin look, advance asynchronously and retain a failed look.
#[test]
fn a_decision_read_does_not_fetch_on_the_request_thread() {
    let name = "a_decision_read_does_not_fetch_on_the_request_thread";
    let Some(interpreter) = interpreter_for(module_path!(), name) else {
        return;
    };
    Python::attach(|py| -> PyResult<()> {
        let evidence = py.import("plangraph.keeper.evidence_decisions")?;
        let adapter = evidence.getattr("DecisionsAdapter")?;
        let kwargs = pyo3::types::PyDict::new(py);
        kwargs.set_item("from_origin", true)?;
        let decisions = adapter.call(("DECISIONS.md",), Some(&kwargs))?;
        evidence.setattr(
            "_origin_git_env",
            PyCFunction::new_closure(py, None, None, |args, _| {
                Ok::<_, PyErr>(pyo3::types::PyDict::new(args.py()).unbind())
            })?,
        )?;
        let book = evidence.getattr("decision_book")?.unbind();
        let handler = py
            .import("plangraph.keeper.api")?
            .getattr("KeeperHandler")?;
        let request_adapter = decisions.clone().unbind();
        let handle = PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            let result = book.bind(py).call1((request_adapter.bind(py),))?;
            args.get_item(0)?.call_method0("end_headers")?;
            Ok::<_, PyErr>(result.unbind())
        })?;
        handler.setattr(
            "_handle",
            py.import("functools")?
                .call_method1("partialmethod", (handle,))?,
        )?;
        let mock = py.import("unittest.mock")?.getattr("Mock")?;
        handler.setattr("end_headers", mock.call0()?)?;

        let reader = thread::current().id();
        let (send, receive) = mpsc::channel();
        let origin = Arc::new(AtomicUsize::new(2));
        let live = Arc::clone(&origin);
        let run = PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            let command = args.get_item(0)?.extract::<Vec<String>>()?;
            let text = match command[3].as_str() {
                "rev-parse" if command[4] == "--verify" => format!("{TRACKING}\n"),
                "rev-parse" => format!("{}\n", command[2]),
                "fetch" => {
                    send.send(thread::current().id()).unwrap();
                    let tip = match live.load(Ordering::SeqCst) {
                        2 => FIRST,
                        3 => SECOND,
                        _ => return Err(PyRuntimeError::new_err("fixture origin unavailable")),
                    };
                    format!("= {TRACKING} {tip} refs/remotes/origin/main\n")
                }
                "cat-file" => match command[5].split_once(':').unwrap().0 {
                    TRACKING => "| D-1 | demo | Tracking decision |\n".into(),
                    FIRST | "origin/main" => "| D-2 | demo | First origin decision |\n".into(),
                    SECOND => "| D-3 | demo | Updated origin decision |\n".into(),
                    other => panic!("unexpected decision commit {other}"),
                },
                other => panic!("unexpected git command {other}"),
            };
            let reply = py.import("types")?.call_method0("SimpleNamespace")?;
            reply.setattr("stdout", pyo3::types::PyBytes::new(py, text.as_bytes()))?;
            Ok::<_, PyErr>(reply.unbind())
        })?;
        py.import("subprocess")?.setattr("run", run)?;
        let request = handler.call_method1("__new__", (&handler,))?;
        request.setattr("path", "/v1/ready")?;
        request.setattr("send_header", mock.call0()?)?;
        let (unpatched, _) = read(&request, "GET")?;
        assert!(unpatched.contains("D-2")?);
        assert_eq!(receive.try_recv().unwrap(), reader);

        let config = interpreter
            .module("types")
            .unwrap()
            .method("SimpleNamespace", &[])
            .unwrap();
        config.set("_data", &interpreter.dict().unwrap()).unwrap();
        super::super::install(&interpreter, &config).unwrap();

        let (seed, headers) = read(&request, "GET")?;
        assert!(seed.contains("D-1")?);
        assert_eq!(headers["Keeper-Decisions-Commit"], TRACKING);
        assert_eq!(
            headers["Keeper-Decisions-Status"],
            format!("refreshing; text may be old; commit={TRACKING}; origin_age_seconds=unknown")
        );
        let adapter = interpreter
            .object(decisions.into_ptr().cast(), "test decisions adapter")
            .unwrap();
        let capsule = adapter.attr(CACHE).unwrap();
        let state = unsafe { state_at::<Arc<Mutex<State>>>(&capsule, STATE) }.unwrap();
        wait_for_refresh(py, state);
        assert_ne!(receive.try_recv().unwrap(), reader);

        origin.store(3, Ordering::SeqCst);
        let (before, headers) = read(&request, "GET")?;
        assert!(before.contains("D-2")?);
        assert!(!before.contains("D-3")?);
        assert!(reported_age(&headers, "current", FIRST) < REFRESH_INTERVAL.as_secs());
        assert!(
            receive.try_recv().is_err(),
            "a GET inside the interval fetched again"
        );

        expire_refresh(state);
        let (during, headers) = read(&request, "GET")?;
        assert!(during.contains("D-2")?);
        assert!(
            reported_age(&headers, "refreshing; text may be old", FIRST)
                >= REFRESH_INTERVAL.as_secs()
        );
        wait_for_refresh(py, state);
        assert_ne!(receive.try_recv().unwrap(), reader);
        let (after, headers) = read(&request, "GET")?;
        assert!(after.contains("D-3")?);
        assert!(!after.contains("D-2")?);
        assert!(reported_age(&headers, "current", SECOND) < REFRESH_INTERVAL.as_secs());

        origin.store(0, Ordering::SeqCst);
        expire_refresh(state);
        read(&request, "GET")?;
        wait_for_refresh(py, state);
        assert_ne!(receive.try_recv().unwrap(), reader);
        let (stale, headers) = read(&request, "GET")?;
        assert!(stale.contains("D-3")?);
        assert!(
            reported_age(
                &headers,
                "stale; text may be old; refresh failed: DecisionsFetchFailed",
                SECOND,
            ) >= REFRESH_INTERVAL.as_secs()
        );
        assert!(
            receive.try_recv().is_err(),
            "a failed look was retried within the interval"
        );

        origin.store(2, Ordering::SeqCst);
        let (post, headers) = read(&request, "POST")?;
        assert!(post.contains("D-2")?);
        assert!(headers.is_empty());
        assert_eq!(receive.try_recv().unwrap(), reader);
        Ok(())
    })
    .unwrap();
}
