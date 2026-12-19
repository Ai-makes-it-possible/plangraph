use crate::{json, namespace, python, Clock, Patch};
use pyo3::{
    exceptions::{PyRuntimeError, PyTimeoutError},
    prelude::*,
    types::*,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

/// Simulate a thread that either completes immediately or consumes its join budget.
fn scheduler<'py>(
    module: &Bound<'py, PyModule>,
    clock: &Clock,
    pending: Arc<AtomicBool>,
) -> PyResult<Patch<'py>> {
    let py = module.py();
    let clock = clock.clone();
    let factory =
        PyCFunction::new_closure(py, None, None, move |args, kwargs| -> PyResult<Py<PyAny>> {
            let py = args.py();
            let target = kwargs.unwrap().get_item("target")?.unwrap().unbind();
            let alive = pending.load(Ordering::Relaxed);
            let start = PyCFunction::new_closure(py, None, None, move |args, _| -> PyResult<()> {
                if !alive {
                    target.bind(args.py()).call0()?;
                }
                Ok(())
            })?;
            let clock = clock.clone();
            let join = PyCFunction::new_closure(py, None, None, move |args, _| -> PyResult<()> {
                if alive {
                    let seconds: f64 = args.get_item(0)?.extract()?;
                    clock.advance((seconds * 1000.0).round() as u64);
                }
                Ok(())
            })?;
            let is_alive = PyCFunction::new_closure(py, None, None, move |_, _| alive)?;
            Ok(namespace(
                py,
                &[
                    ("start", start.as_any()),
                    ("join", join.as_any()),
                    ("is_alive", is_alive.as_any()),
                ],
            )?
            .unbind())
        })?;
    Patch::set(
        module.as_any(),
        "threading",
        &namespace(py, &[("Thread", factory.as_any())])?,
    )
}

/// Exercise completion, the exact timeout budget and exception class handling.
#[test]
fn guarded_ok_timeout_and_error() {
    python(|py| {
        let shadow = py.import("plangraph.planner.jev_shadow")?;
        let clock = Clock::default();
        let pending = Arc::new(AtomicBool::new(false));
        let _threads = scheduler(&shadow, &clock, pending.clone())?;
        let completed = PyCFunction::new_closure(py, None, None, |_, _| 5)?;
        let failure = PyCFunction::new_closure(py, None, None, |_, _| -> PyResult<()> {
            Err(PyRuntimeError::new_err("fixture"))
        })?;
        let call =
            |callback: &Bound<'_, PyCFunction>, wait| -> PyResult<(String, Option<i32>, String)> {
                shadow.call_method1("guarded", (callback, wait))?.extract()
            };
        assert_eq!(call(&completed, 1.0)?, ("ok".into(), Some(5), "".into()));
        assert_eq!(
            call(&failure, 1.0)?,
            ("error".into(), None, "RuntimeError".into())
        );
        pending.store(true, Ordering::Relaxed);
        assert_eq!(
            call(&completed, 0.1)?,
            ("timeout".into(), None, "no answer within 0.1s".into())
        );
        assert_eq!(clock.millis(), 100);
        Ok(())
    });
}

/// One guarded wait covers all routing questions while the chosen route survives.
#[test]
fn timeout_is_bounded_and_reported_for_every_kind() {
    python(|py| {
        let shadow = py.import("plangraph.planner.jev_shadow")?;
        let clock = Clock::default();
        let _threads = scheduler(&shadow, &clock, Arc::new(AtomicBool::new(true)))?;
        let card = json(
            py,
            r#"{"key":"demo:A","outcome":"verify","estimate_tokens":40000,"risk_tags":[],"window_class":null}"#,
        )?;
        let route = py
            .import("plangraph.planner.routing")?
            .call_method1("route_card", (&card,))?;
        let cfg = config(py)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("cfg", &cfg)?;
        let rows = shadow
            .call_method("shadow_routing", (&card, &route), Some(&kwargs))?
            .cast_into::<PyList>()?;
        assert_eq!(rows.len(), 4);
        for row in rows {
            assert_eq!(row.get_item("status")?.extract::<String>()?, "timeout");
            assert_eq!(
                row.get_item("reason")?.extract::<String>()?,
                "no answer within 0.8s"
            );
            assert!(row.get_item("jev_answer")?.is_none());
        }
        assert_eq!(clock.millis(), 800);
        Ok(())
    });
}

/// API config with an explicit synthetic timeout and credential source.
fn config(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let args = PyDict::new(py);
    args.set_item("mode", "api")?;
    args.set_item("url", "http://127.0.0.1:1")?;
    args.set_item("timeout_s", 0.3)?;
    args.set_item("key_source", "env:JEV_API_KEY")?;
    py.import("plangraph.planner.jev_client")?
        .getattr("JevConfig")?
        .call((), Some(&args))
}

/// A slow transport consumes only its supplied budget and returns a typed timeout row.
#[test]
fn timeout_is_recorded_and_bounded() {
    python(|py| {
        let client = py.import("plangraph.planner.jev_client")?;
        let clock = Clock::default();
        let _time = clock.install(&client)?;
        let elapsed = clock.clone();
        let opener = PyCFunction::new_closure(py, None, None, move |_, kwargs| -> PyResult<()> {
            let wait: f64 = kwargs.unwrap().get_item("timeout")?.unwrap().extract()?;
            elapsed.advance((wait * 1000.0).round() as u64);
            Err(PyTimeoutError::new_err("fixture"))
        })?;
        let args = PyDict::new(py);
        args.set_item("opener", opener)?;
        args.set_item("env", json(py, r#"{"JEV_API_KEY":"fixture-credential"}"#)?)?;
        let answers = client.call_method(
            "ask",
            (
                "fixture",
                json(py, r#"{"q":{"criteria":{"yes":"fixture"}}}"#)?,
                config(py)?,
            ),
            Some(&args),
        )?;
        let row = answers.get_item("q")?;
        assert_eq!(row.getattr("status")?.extract::<String>()?, "timeout");
        assert_eq!(
            row.getattr("reason")?.extract::<String>()?,
            "timeout after 0.3s"
        );
        assert_eq!(row.getattr("latency_ms")?.extract::<u64>()?, 300);
        assert_eq!(clock.millis(), 300);
        Ok(())
    });
}

/// Validate the rule plan and the QC row through both adverse observation paths.
#[test]
fn a_bad_jev_never_blocks_plan_actions_or_changes_the_plan() {
    python(|py| {
        let shadow = py.import("plangraph.planner.jev_shadow")?;
        let client = py.import("plangraph.planner.jev_client")?;
        let actions = py.import("plangraph.review.actions")?;
        let verdict = json(py, r#"{"verdict":"fix","reason":"fixture","findings":[]}"#)?;
        let baseline_args = PyDict::new(py);
        let no_shadow = PyCFunction::new_closure(py, None, None, |_, _| ())?;
        baseline_args.set_item("shadow", no_shadow)?;
        let baseline = actions.call_method(
            "plan_actions",
            (&verdict, "P1", "demo:A"),
            Some(&baseline_args),
        )?;
        let observed = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
        let rows = observed.clone();
        let sink = PyCFunction::new_closure(py, None, None, move |args, _| -> PyResult<bool> {
            let row = args.get_item(0)?;
            assert!(row.get_item("jev_answer")?.is_none());
            rows.lock().unwrap().push((
                row.get_item("kind")?.extract()?,
                row.get_item("status")?.extract()?,
            ));
            Ok(true)
        })?;
        let ask = PyCFunction::new_closure(py, None, None, |args, _| -> PyResult<Py<PyDict>> {
            let py = args.py();
            let kwargs = PyDict::new(py);
            kwargs.set_item("status", "unavailable")?;
            kwargs.set_item("reason", "fixture")?;
            let answer = py
                .import("plangraph.planner.jev_client")?
                .getattr("JevAnswer")?
                .call((), Some(&kwargs))?;
            let result = PyDict::new(py);
            result.set_item("qc_accept", answer)?;
            Ok(result.unbind())
        })?;
        let _ask = Patch::set(client.as_any(), "ask", ask.as_any())?;
        let pending = Arc::new(AtomicBool::new(false));
        let clock = Clock::default();
        let _threads = scheduler(&shadow, &clock, pending.clone())?;
        let options = PyDict::new(py);
        options.set_item("cfg", config(py)?)?;
        options.set_item("sink", sink)?;
        let hook = shadow.call_method("qc_hook", (), Some(&options))?;
        let call = PyDict::new(py);
        call.set_item("shadow", hook)?;
        for waits in [false, true] {
            pending.store(waits, Ordering::Relaxed);
            assert!(actions
                .call_method("plan_actions", (&verdict, "P1", "demo:A"), Some(&call))?
                .eq(&baseline)?);
        }
        assert_eq!(
            *observed.lock().unwrap(),
            [
                ("qc_accept".into(), "unavailable".into()),
                ("qc_accept".into(), "timeout".into())
            ]
        );
        assert_eq!(clock.millis(), 800);
        Ok(())
    });
}
