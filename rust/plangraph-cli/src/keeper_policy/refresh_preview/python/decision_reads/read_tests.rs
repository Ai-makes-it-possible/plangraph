//! Exercise the read/write boundary through the actual adapter and request hooks.
use super::{state_at, State, CACHE, MAX_AGE, REFRESH_INTERVAL, STATE};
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
const THIRD: &str = "dddddddddddddddddddddddddddddddddddddddd";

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
        while state.lock().unwrap().inflight.is_some() {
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
    let (actual, age) = value
        .rsplit_once(&format!("; commit={commit}; origin_age_seconds="))
        .unwrap_or_else(|| panic!("unexpected decision status: {value}"));
    let expected = status.replace("{age}", age);
    assert_eq!(actual, expected);
    age.parse().unwrap()
}

/// GETs bound the age of the origin look, and a POST reads fresh inside the interval.
#[test]
fn decision_reads_share_an_origin_look_and_stop_serving_expired_text() {
    let name = "decision_reads_share_an_origin_look_and_stop_serving_expired_text";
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
        let pause = Arc::new(Mutex::new(None::<mpsc::Receiver<()>>));
        let paused = Arc::clone(&pause);
        let origin = Arc::new(AtomicUsize::new(2));
        let live = Arc::clone(&origin);
        let run = PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            let command = args.get_item(0)?.extract::<Vec<String>>()?;
            let tip = match live.load(Ordering::SeqCst) {
                2 => Some(FIRST),
                3 => Some(SECOND),
                4 => Some(THIRD),
                _ => None,
            };
            let text = match command[3].as_str() {
                "rev-parse" if command[4] == "--verify" => format!("{TRACKING}\n"),
                "rev-parse" => format!("{}\n", command[2]),
                "fetch" => {
                    send.send(thread::current().id()).unwrap();
                    let pause = paused.lock().unwrap().take();
                    if let Some(pause) = pause {
                        py.detach(move || pause.recv_timeout(Duration::from_secs(5))).unwrap();
                    }
                    let tip = tip.ok_or_else(|| PyRuntimeError::new_err("fixture origin unavailable"))?;
                    format!("= {TRACKING} {tip} refs/remotes/origin/main\n")
                }
                "cat-file" => {
                    let reference = command[5].split_once(':').unwrap().0;
                    match if reference == "origin/main" { tip.unwrap() } else { reference } {
                        TRACKING => "| D-1 | demo | Tracking decision |\n".into(),
                        FIRST => "| D-2 | demo | First origin decision |\n".into(),
                        SECOND => "| D-3 | demo | Updated origin decision |\n".into(),
                        THIRD => "| D-4 | demo | Decision published during the idle period |\n".into(),
                        other => panic!("unexpected decision commit {other}"),
                    }
                }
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

        let (first, headers) = read(&request, "GET")?;
        assert!(first.contains("D-2")?);
        assert!(!first.contains("D-1")?);
        assert!(reported_age(&headers, "current", FIRST) < REFRESH_INTERVAL.as_secs());
        let adapter = interpreter
            .object(decisions.into_ptr().cast(), "test decisions adapter")
            .unwrap();
        let capsule = adapter.attr(CACHE).unwrap();
        let state = unsafe { state_at::<Arc<Mutex<State>>>(&capsule, STATE) }.unwrap();
        wait_for_refresh(py, state);
        assert_ne!(receive.try_recv().unwrap(), reader);

        origin.store(3, Ordering::SeqCst);
        state.lock().unwrap().view.last_success = Some(Instant::now() - Duration::from_secs(2));
        let (before, headers) = read(&request, "GET")?;
        assert!(before.contains("D-2")?);
        assert!(!before.contains("D-3")?);
        assert!(reported_age(&headers, "checked {age} seconds ago", FIRST) >= 2);
        assert!(
            receive.try_recv().is_err(),
            "a GET inside the interval fetched again"
        );

        expire_refresh(state);
        let (during, headers) = read(&request, "GET")?;
        assert!(during.contains("D-2")?);
        assert!(
            reported_age(&headers, "checked {age} seconds ago; refreshing", FIRST)
                >= REFRESH_INTERVAL.as_secs()
        );
        wait_for_refresh(py, state);
        assert_ne!(receive.try_recv().unwrap(), reader);
        let (after, headers) = read(&request, "GET")?;
        assert!(after.contains("D-3")?);
        assert!(!after.contains("D-2")?);
        assert!(reported_age(&headers, "checked {age} seconds ago", SECOND) < REFRESH_INTERVAL.as_secs());

        origin.store(4, Ordering::SeqCst);
        state.lock().unwrap().view.last_success = Some(Instant::now() - MAX_AGE);
        let (after_idle, headers) = read(&request, "GET")?;
        assert!(after_idle.contains("D-4")?);
        assert!(!after_idle.contains("D-3")?);
        assert!(reported_age(&headers, "current", THIRD) < REFRESH_INTERVAL.as_secs());
        assert_ne!(receive.try_recv().unwrap(), reader);

        origin.store(0, Ordering::SeqCst);
        expire_refresh(state);
        read(&request, "GET")?;
        wait_for_refresh(py, state);
        assert_ne!(receive.try_recv().unwrap(), reader);
        let (stale, headers) = read(&request, "GET")?;
        assert!(stale.contains("D-4")?);
        assert!(
            reported_age(
                &headers,
                "checked {age} seconds ago; refresh failed: DecisionsFetchFailed",
                THIRD,
            ) >= REFRESH_INTERVAL.as_secs()
        );
        assert!(
            receive.try_recv().is_err(),
            "a failed look was retried within the interval"
        );

        let (main, _) = read(&request, "POST")?;
        assert_eq!(receive.try_recv().unwrap(), reader);
        state.lock().unwrap().view.last_success = Some(Instant::now() - MAX_AGE);
        let (expired, headers) = read(&request, "GET")?;
        assert!(expired.eq(main)?);
        assert!(!headers.contains_key("Keeper-Decisions-Commit"));
        let status = &headers["Keeper-Decisions-Status"];
        assert!(status.starts_with("unavailable; refresh failed: DecisionsFetchFailed; commit=unknown; origin_age_seconds="));
        assert_ne!(receive.try_recv().unwrap(), reader);

        origin.store(2, Ordering::SeqCst);
        let (release, paused) = mpsc::channel();
        *pause.lock().unwrap() = Some(paused);
        let requests = [request.clone(), handler.call_method1("__new__", (&handler,))?];
        requests[1].setattr("path", "/v1/show/demo:ITEM")?;
        requests[1].setattr("send_header", mock.call0()?)?;
        let requests = requests.map(Bound::unbind);
        let receive = py.detach(move || {
            let readers = requests.map(|request| thread::spawn(move || Python::attach(|py| {
                let (rows, headers) = read(request.bind(py), "GET").unwrap();
                assert!(rows.contains("D-2").unwrap());
                assert!(reported_age(&headers, "current", FIRST) < REFRESH_INTERVAL.as_secs());
            })));
            assert_ne!(receive.recv_timeout(Duration::from_secs(5)).unwrap(), reader);
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                // One state reference, one worker reference, and both waiting readers.
                if state.lock().unwrap().inflight.as_ref().is_some_and(|look| Arc::strong_count(look) == 4) {
                    break;
                }
                assert!(Instant::now() < deadline, "readers did not join one origin look");
                thread::sleep(Duration::from_millis(5));
            }
            release.send(()).unwrap();
            for reader in readers {
                reader.join().unwrap();
            }
            assert!(receive.try_recv().is_err(), "concurrent GETs fetched twice");
            receive
        });

        origin.store(3, Ordering::SeqCst);
        let (post, headers) = read(&request, "POST")?;
        assert!(post.contains("D-3")?);
        assert!(headers.is_empty());
        assert_eq!(receive.try_recv().unwrap(), reader);
        Ok(())
    })
    .unwrap();
}
