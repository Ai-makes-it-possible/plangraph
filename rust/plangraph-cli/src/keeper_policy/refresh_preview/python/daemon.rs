//! Bind the native merge endpoint after the original Keeper server is ready.
mod pick_card;
use super::{
    batch::{invoke, keywords, method},
    Api, Object, Python, Raw, Result,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::marker::PhantomData;

static READY: super::MethodDef = method(c"native_merge_ready", ready);
static CONTROL: super::MethodDef = method(c"native_merge_control", control);
static RECORD_FAILURE: super::MethodDef = method(c"native_merge_scan_failure", record_scan_failure);
static SIGNAL_HANDLERS: super::MethodDef = method(c"native_signal_handlers", signals);
static VERIFY_DECISIONS: super::MethodDef =
    keywords(c"native_verify_decisions_at_start", verify_decisions);

/// Bind Store hooks before spawning the HTTP thread and invoking the daemon's ready callback.
pub fn run_keeper_daemon(
    config: &pyo3::Bound<'_, pyo3::PyAny>,
    settings: &pyo3::Bound<'_, pyo3::PyAny>,
) -> Result<i32> {
    let py = Python(Api::load(libc::RTLD_DEFAULT)?, PhantomData);
    let config = py.object(config.clone().into_ptr().cast(), "use Keeper config")?;
    let settings = py.object(settings.clone().into_ptr().cast(), "use Keeper settings")?;
    py.bind_store_rules()?;
    let store = py.module("plangraph.keeper.store")?.attr("Store")?;
    let data = config.attr("_data")?;
    let spawner_claims = super::spawner_claims::enabled(&py, &data)?;
    if spawner_claims {
        super::spawner_claims::install_preflight(&py, &store)?;
    }
    py.bind_spec_gate(&store, &data)?;
    super::decision_rows::install(&py, &config)?;
    super::decision_reads::install(&py, &config)?;
    let api = py.module("plangraph.keeper.api")?;
    let serve = py.scoped_callable(&VERIFY_DECISIONS, &api.attr("make_server")?)?;
    api.set("make_server", &serve)?;
    super::http_errors::install(&py)?;
    super::project_access::install(&py, &store)?;
    pick_card::install(&py, &api)?;
    super::dep_audit::install(&py, &store)?;
    super::claim_activity::install(&py, &store, &data)?;
    super::batch_graph::install(&py)?;
    super::spawner_claims::install_lease_fences(&py, &store)?;
    super::spawner_claims::install(&py, &store, spawner_claims)?;
    let ready = py.daemon_ready(&settings)?;
    py.call_daemon(&config, &ready)
}

impl Python {
    /// Wrap the function of `module` that takes the signals, so that they stay recorded.
    pub(in super::super) fn record_senders_after(
        &self,
        module: &Object<'_>,
        name: &str,
    ) -> Result<()> {
        let original = module.attr(name)?;
        module.set(name, &self.scoped_callable(&SIGNAL_HANDLERS, &original)?)
    }

    pub(in super::super) fn json<T: Serialize>(&self, value: &T) -> Result<Object<'_>> {
        let data =
            serde_json::to_string(value).map_err(|err| format!("encode Keeper exchange: {err}"))?;
        self.module("json")?.method("loads", &[&self.text(&data)?])
    }

    pub(in super::super) fn daemon_ready(&self, settings: &Object<'_>) -> Result<Object<'_>> {
        self.scoped_callable(&READY, settings)
    }

    /// Start the installed daemon from the interpreter initialized by the CLI.
    pub(in super::super) fn run_daemon(
        &self,
        config: &Object<'_>,
        settings: &Object<'_>,
    ) -> Result<i32> {
        pyo3::Python::attach(|py| run_keeper_daemon(&config.to_bound(py), &settings.to_bound(py)))
    }

    /// Run the daemon until it stops, with the sender of a signal recorded ahead of its handlers.
    pub(in super::super) fn call_daemon(
        &self,
        config: &Object<'_>,
        ready: &Object<'_>,
    ) -> Result<i32> {
        let daemon = self.module("plangraph.keeper.daemon")?;
        self.record_senders_after(&daemon, "_install_signals")?;
        daemon
            .attr("run")?
            .call(&[config], &[("ready", ready)])?
            .decode_json()
    }

    /// Save the caught scan exception before Keeper publishes the failed generation.
    pub(in super::super) fn capture_scan_failures(
        &self,
        refresh: &Object<'_>,
    ) -> Result<Object<'_>> {
        let failure = self.dict()?;
        refresh.set(
            "_record_scan_failure",
            &self.scoped_callable(&RECORD_FAILURE, &failure)?,
        )?;
        Ok(failure)
    }

    /// Return details for this generation. A failed build without an exception exceeded its budget.
    pub(in super::super) fn scan_failure(
        &self,
        refresh: &Object<'_>,
        failure: &Object<'_>,
    ) -> Result<Value> {
        let generation = refresh.attr("_generation")?.decode_json::<u64>()?;
        let recorded = failure.method("get", &[&self.text("current")?])?;
        let recorded = recorded
            .decode_json::<Option<(u64, Value)>>()?
            .filter(|(seen, _)| *seen == generation)
            .map(|(_, reply)| reply);
        let limit = refresh.attr("SCAN_BUDGET_SECONDS")?;
        let limit = self.module("builtins")?.method("str", &[&limit])?;
        let seconds = self
            .decode(&limit)?
            .parse::<f64>()
            .ok()
            .filter(|limit| limit.is_finite());
        let mut reply = recorded.unwrap_or_else(|| {
            json!({
                "scan": "failed", "error": "budget_exceeded", "step": "scan", "seconds": seconds,
                "reason": "merge index refresh exceeded its scan budget",
            })
        });
        reply["generation"] = json!(generation);
        reply["budget_seconds"] = json!(seconds);
        reply["phase"] = json!("refresh");
        reply["apply_started"] = json!(false);
        Ok(reply)
    }

    /// Run native I/O without holding the interpreter lock or touching Python objects.
    pub(in super::super) fn native<T>(&self, work: impl FnOnce() -> T) -> T {
        struct Restore<'a>(&'a super::Api, Raw);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                unsafe { (self.0.restore_gil)(self.1) };
            }
        }
        let _restore = Restore(&self.0, unsafe { (self.0.release_gil)() });
        work()
    }

    /// Enter a Keeper lock or I/O context and always leave it before reporting a Rust error.
    pub(in super::super) fn with<'py, T>(
        &'py self,
        manager: &Object<'py>,
        work: impl FnOnce(Object<'py>) -> Result<T>,
    ) -> Result<T> {
        let none = self.module("builtins")?.attr("None")?;
        let view = manager.method("__enter__", &[])?;
        let result = work(view);
        manager.method("__exit__", &[&none, &none, &none])?;
        result
    }
}

/// Check both directions of the source change after the daemon has acquired the schema lock.
unsafe extern "C" fn verify_decisions(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        super::super::deployment::verify_decisions(py, &args.tuple_at(1)?)?;
        original.forward_keywords(&args, kwargs)
    })
}

/// The native startup path must validate the source before the server can bind a listener.
#[cfg(all(test, unix))]
#[test]
fn native_server_creation_checks_the_decision_source() {
    use super::super::daemon::test_support::{interpreter_for, start_daemon_without_serving};
    let Some(py) = interpreter_for(
        module_path!(),
        "native_server_creation_checks_the_decision_source",
    ) else {
        return;
    };
    start_daemon_without_serving(&py);
    let config = py
        .module("types")
        .unwrap()
        .method("SimpleNamespace", &[])
        .unwrap();
    config
        .set(
            "_data",
            &py.json(&json!({"decision_source":"invalid"})).unwrap(),
        )
        .unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let api = py.module("plangraph.keeper.api").unwrap();
    let ready = api
        .attr("make_server")
        .unwrap()
        .call_preserving_error(&[&none, &config], || Ok(()))
        .unwrap();
    assert!(ready.is_none(), "server creation skipped source validation");
    let (_, error, _) = py.take_exception().unwrap();
    let message = py
        .module("builtins")
        .unwrap()
        .method("str", &[&error])
        .unwrap();
    assert!(py
        .decode(&message)
        .unwrap()
        .contains("decision_source must be log or keeper"));
}

/// Install native processing after the authenticated Keeper server is ready.
unsafe extern "C" fn ready(settings: Raw, args: Raw) -> Raw {
    invoke(settings, args, |py, settings, args| {
        let server = args.tuple_at(0)?;
        py.bind_delivery_gate()?;
        let store = server.attr("store")?;
        let builtins = py.module("builtins")?;
        let none = builtins.attr("None")?;
        // Fixtures can invoke ready directly. In the daemon, run_keeper_daemon has already
        // bound the Store rules beneath the batch hooks.
        #[cfg(test)]
        if store.attr_or_none("_native_batch_graph_installed")?.value == none.value {
            py.bind_spec_prerequisites(&store)?;
            py.bind_keeper_rules(&store)?;
        }
        py.bind_direct_decision_close(&store)?;
        let config = builtins.method("getattr", &[&server, &py.text("config")?, &none])?;
        py.bind_commit_aliases(&config)?;
        let raw = builtins.method("getattr", &[&config, &py.text("_data")?, &py.dict()?])?;
        py.bind_plain_merge_projects(&store, &raw.decode_json()?)?;
        super::super::release::install_gate(py, &store)?;
        let refresh = server.attr("merge_refresh")?;
        let original = refresh.attr("control")?;
        let failure = py.capture_scan_failures(&refresh)?;
        // Start/resume and scoped refreshes use the same bounded scan.
        let read = refresh.attr("_read_candidates")?;
        refresh.set("_read_candidates", &py.batch_snapshot(&read)?)?;
        py.bind_release_snapshot(&refresh)?;
        let data = py.arguments(&[&server, &settings, &original, &failure])?;
        refresh.set("control", &py.scoped_callable(&CONTROL, &data)?)?;
        super::reconcile::install(py, &server)?;
        super::feeder_backoff::install(py)?;
        super::part_reconcile::install(py, &server, &raw)?;
        super::review_return::install(py)?;
        super::lift::install(py, &raw.decode_json()?)?;
        super::request_rss::install(py)?;
        super::pr_list::install(py)?;
        py.bind_decision_sync()?;
        let settings: Value = settings.decode_json()?;
        if let Some(path) = settings["ready_file"].as_str() {
            let (host, port): (String, u16) = server.attr("server_address")?.decode_json()?;
            let bytes =
                serde_json::to_vec(&json!({"host":host,"port":port})).map_err(|e| e.to_string())?;
            pg_worker_core::run::record_io::atomic_write_private(
                std::path::Path::new(path),
                &bytes,
            )
            .map_err(|e| e.to_string())?;
        }
        eprintln!("{}", crate::keeper_policy::NATIVE_REFRESH_READY);
        Ok(Some(py.module("builtins")?.attr("None")?))
    })
}

/// Record the sender again after the Keeper took the signals for itself.
unsafe extern "C" fn signals(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        original.call(&[&args.tuple_at(0)?], &[])?;
        crate::keeper_policy::signal_sender::record_senders();
        Ok(Some(py.module("builtins")?.attr("None")?))
    })
}

/// Preserve the legacy control verbs and enrich a failed status with the builder's reason.
unsafe extern "C" fn control(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let action = args.tuple_at(0)?;
        let verb = action.decode_json::<Value>()?;
        if verb.is_object() {
            return super::super::daemon::control(
                py,
                &data.tuple_at(0)?,
                &data.tuple_at(1)?,
                &action,
            )
            .map(Some);
        }
        let reply = match verb.as_str() {
            Some("start" | "resume" | "status") => with_generation(py, &data, &action)?,
            _ => data
                .tuple_at(2)?
                .call_preserving_error(&[&action], || Ok(()))?,
        };
        if let Some(reply) = &reply {
            if reply.decode_json::<Value>()?["scan"] == "failed" {
                let refresh = data.tuple_at(0)?.attr("merge_refresh")?;
                return py
                    .json(&py.scan_failure(&refresh, &data.tuple_at(3)?)?)
                    .map(Some);
            }
        }
        Ok(reply)
    })
}

/// Run a control verb and name its generation, both under the refresh lock that guards the state.
fn with_generation<'py>(
    py: &'py Python,
    data: &Object<'py>,
    action: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let refresh = data.tuple_at(0)?.attr("merge_refresh")?;
    let lock = refresh.attr("_lock")?;
    // Everything that can fail is read first: no early return may keep the lock.
    let control = refresh.attr("_control")?;
    let arguments = py.arguments(&[action])?;
    lock.method("acquire", &[])?;
    let release = || lock.method("release", &[]).map(drop);
    let Some(reply) = control.forward_preserving_error(&arguments, || Ok(()))? else {
        return py.preserve_error(release);
    };
    let generation = refresh.attr("_generation");
    release()?;
    reply.method("__setitem__", &[&py.text("generation")?, &generation?])?;
    Ok(Some(reply))
}

/// Return None to the Python builder so its failed scan publishes no index.
unsafe extern "C" fn record_scan_failure(failure: Raw, args: Raw) -> Raw {
    invoke(failure, args, |py, failure, args| {
        if let Err(error) = save_scan_failure(py, &failure, &args) {
            eprintln!("keeper: cannot record merge scan failure: {error}");
        }
        Ok(Some(py.module("builtins")?.attr("None")?))
    })
}

/// Report expected refusals and a path-free source location for unexpected exceptions.
fn save_scan_failure(py: &Python, failure: &Object<'_>, args: &Object<'_>) -> Result<()> {
    let generation = args.tuple_at(0)?.decode_json::<u64>()?;
    let started = args.tuple_at(1)?.decode_json::<f64>()?;
    let exception = args.tuple_at(2)?;
    let errors = py.module("plangraph.keeper.errors")?;
    let site = py.decode(&errors.method("failure_site", &[&exception])?)?;
    let refused = py
        .module("builtins")?
        .method("isinstance", &[&exception, &errors.attr("Refused")?])?
        .truth()?;
    let (error, reason) = if refused {
        let error = py.decode(&exception.attr("code")?)?;
        let reason = py.decode(&exception.attr("msg")?)?;
        (error, pg_worker_core::redact::redact(&reason))
    } else {
        ("scan_error".into(), site.clone())
    };
    let now = py
        .module("plangraph.keeper.api_routes")?
        .method("monotonic", &[])?
        .decode_json::<f64>()?;
    let reply = json!({"scan": "failed", "error": error, "reason": reason, "step": site,
                       "seconds": (now - started).max(0.0)});
    failure.method(
        "__setitem__",
        &[&py.text("current")?, &py.json(&(generation, reply))?],
    )?;
    Ok(())
}
