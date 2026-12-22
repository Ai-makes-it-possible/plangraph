//! Start no child process and open no connection while a write request holds the request lock.
//! A git, gh, helper or HTTP call that would do so unwinds the whole verb, runs without the lock,
//! and the verb starts again with the recorded outcome, so every check still runs in one hold.
mod record;
#[cfg(test)]
mod tests;

use super::{batch::method, Object, Python, Raw, Result};
use record::{keywords, Request, REQUESTS};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicI64, Ordering};

static WRITE: super::MethodDef = method(c"native_unlocked_write", write);
static RUN: super::MethodDef = keywords(c"native_recorded_run", record::run);
static READ: super::MethodDef = keywords(c"native_recorded_read", record::read);
static STORE_RUN: super::MethodDef = keywords(c"native_checked_run", store_run);
static CHECKED: super::MethodDef = method(c"native_checked_verb", checked);
static CONTROL: super::MethodDef = method(c"native_commit_seen", control);
static SIGNAL: super::MethodDef = method(c"native_unlocked_signal", signal);
static NEXT: AtomicI64 = AtomicI64::new(1);
/// Past this many repeats the call runs under the lock, so a busy keeper still finishes.
const ATTEMPTS: usize = 64;

impl Python {
    /// Install the recorder before the daemon serves its first request.
    pub(super) fn bind_unlocked_reads(&self) -> Result<()> {
        let builtins = self.module("builtins")?;
        let none = builtins.attr("None")?;
        // Threads that never ran a write request must read `None`, not raise.
        let variable = self.module("contextvars")?.attr("ContextVar")?.call(
            &[&self.text("keeper_request_reads")?],
            &[("default", &none)],
        )?;
        let miss = builtins.method(
            "type",
            &[
                &self.text("KeeperReadUnderLock")?,
                &self.arguments(&[&builtins.attr("BaseException")?])?,
                &self.dict()?,
            ],
        )?;
        let shared = self.arguments(&[&variable, &miss])?;
        let subprocess = self.module("subprocess")?;
        let run = self.arguments(&[&shared, &subprocess.attr("run")?, &self.text("process")?])?;
        subprocess.set("run", &self.scoped_callable(&RUN, &run)?)?;
        let partialmethod = self.module("functools")?.attr("partialmethod")?;
        let bind = |module: &str, class: &str, name: &str, label: &str| -> Result<()> {
            let owner = self.module(module)?.attr(class)?;
            let payload = self.arguments(&[&shared, &owner.attr(name)?, &self.text(label)?])?;
            let native = self.scoped_callable(&READ, &payload)?;
            owner.set(name, &partialmethod.call(&[&native], &[])?)
        };
        bind(
            "plangraph.keeper.evidence_forgejo",
            "ForgejoStatusAdapter",
            "_get",
            "forgejo",
        )?;
        bind(
            "plangraph.keeper.evidence_semaphore",
            "SemaphoreAdapter",
            "get",
            "semaphore",
        )?;
        for (module, name, label, definition) in [
            (
                "plangraph.keeper.evidence_decisions",
                "read_decisions_origin",
                "decisions",
                &READ,
            ),
            (
                "plangraph.planner.github_adapter",
                "_default_opener",
                "github",
                &READ,
            ),
            (
                "plangraph.inbox.temporal_signal",
                "_post",
                "signal",
                &SIGNAL,
            ),
        ] {
            let owner = self.module(module)?;
            let payload = self.arguments(&[&shared, &owner.attr(name)?, &self.text(label)?])?;
            owner.set(name, &self.scoped_callable(definition, &payload)?)?;
        }
        for (module, class, name, definition) in [
            (
                "plangraph.keeper.api",
                "KeeperHandler",
                "_request_write",
                &WRITE,
            ),
            ("plangraph.keeper.store", "Store", "_run", &STORE_RUN),
            (
                "plangraph.keeper.db_pg",
                "PgConnection",
                "_control",
                &CONTROL,
            ),
        ] {
            let owner = self.module(module)?.attr(class)?;
            let payload = self.arguments(&[&shared, &owner.attr(name)?])?;
            let native = self.scoped_callable(definition, &payload)?;
            owner.set(name, &partialmethod.call(&[&native], &[])?)?;
        }
        Ok(())
    }

    /// The write request this context belongs to; `None` outside one.
    fn request_id(&self, variable: &Object<'_>) -> Result<Option<i64>> {
        variable.method("get", &[])?.decode_json()
    }

    /// Whether this context's request timer holds the request lock right now.
    fn holds(&self) -> Result<bool> {
        let timer = self
            .module("plangraph.keeper.timing")?
            .attr("_request_timer")?
            .method("get", &[])?;
        // A committed read is timed without a lock.
        Ok(timer.truth()? && timer.attr("lock")?.truth()?)
    }

    /// The context manager that gives the request lock back for the calls inside it.
    fn unlocked(&self) -> Result<Object<'_>> {
        self.module("plangraph.keeper.timing")?
            .method("outside_request_lock", &[])
    }
}

/// The item keys whose epoch and state a repeated verb must find unchanged.
/// Claims compare their own prepared item and keep their own refusal texts.
fn keys(verb: &str, body: &Value) -> Vec<String> {
    if matches!(verb, "claim" | "claim_batch" | "worker_claim") {
        return Vec::new();
    }
    let ops = body["ops"].as_array().into_iter().flatten();
    std::iter::once(body)
        .chain(ops)
        .filter_map(|part| part["key"].as_str().map(str::to_owned))
        .collect()
}

/// `[epoch, state]` of each key as the store holds it now.
fn states(py: &Python, store: &Object<'_>, keys: &[String]) -> Result<Vec<(String, Value)>> {
    keys.iter()
        .map(|key| {
            let resolved = store.method("resolve_key", &[&py.text(key)?])?;
            let item = store.method("_item", &[&resolved])?;
            let state = if item.truth()? {
                let item: Value = item.decode_json()?;
                json!([item["epoch"], item["state"]])
            } else {
                Value::Null
            };
            Ok((key.clone(), state))
        })
        .collect()
}

/// Whether the verb's decision reads can be fetched before its first attempt.
fn reads_decisions(verb: &str, body: &Value) -> bool {
    let decision = |part: &Value| part["kind"] == "decision";
    match verb {
        "close_on_decision" => body["decision_ref"].is_null(),
        "add_evidence" | "add_evidence_router" => decision(body),
        "apply_ops" => body["ops"].as_array().is_some_and(|ops| {
            ops.iter()
                .any(|op| op["op"] == "close_on_decision" || decision(op))
        }),
        _ => false,
    }
}

/// Fetch the decisions document before the first attempt; a failure is recorded for the verb.
fn prefetch(py: &Python, store: &Object<'_>) -> Result<()> {
    let decisions = store.method("_adapter", &[&py.text("decisions")?])?;
    if !decisions.truth()? || !decisions.attr_or_none("_from_origin")?.truth()? {
        return Ok(());
    }
    py.with(&py.unlocked()?, |_| {
        let yes = py.module("builtins")?.attr("True")?;
        if decisions
            .attr("_document")?
            .call(&[], &[("_strict", &yes)])
            .is_err()
        {
            eprintln!("keeper: the decisions document was not readable before the lock");
        }
        Ok(())
    })
}

/// `KeeperHandler._request_write`, repeated until the verb ran without starting a call.
unsafe extern "C" fn write(data: Raw, args: Raw) -> Raw {
    super::batch::invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let (variable, miss) = (shared.tuple_at(0)?, shared.tuple_at(1)?);
        let original = data.tuple_at(1)?;
        let handler = args.tuple_at(0)?;
        let name = args.tuple_at(1)?;
        let body = args.tuple_at(2)?;
        let verb = py.decode(&name)?;
        let input: Value = body.decode_json().unwrap_or(Value::Null);
        let server = handler.attr("server")?;
        // A refresh control runs its own unlocked pass and must see fresh repositories.
        if !py.holds()? || !input["refresh"].is_null() {
            return original.call_preserving_error(
                &[
                    &handler,
                    &name,
                    &body,
                    &args.tuple_at(3)?,
                    &args.tuple_at(4)?,
                ],
                || Ok(()),
            );
        }
        let store = server.attr("store")?;
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        REQUESTS.insert(id);
        let token = variable.method("set", &[&py.int(id)?])?;
        let reply = (|| {
            if reads_decisions(&verb, &input) {
                prefetch(py, &store)?;
            }
            let copy = py.module("copy")?.attr("deepcopy")?;
            for attempt in 1.. {
                REQUESTS.with(id, |request: &mut Request| {
                    request.start(attempt > ATTEMPTS)
                });
                // The route may edit its body, so each attempt receives its own.
                let fresh = copy.call(&[&body], &[])?;
                let call = py.arguments(&[
                    &handler,
                    &name,
                    &fresh,
                    &args.tuple_at(3)?,
                    &args.tuple_at(4)?,
                ])?;
                if let Some(value) = py.call_raw(&original, &call, None) {
                    if attempt > 1 {
                        eprintln!("keeper: unlocked_reads verb={verb} attempts={attempt}");
                    }
                    return value.map(Some);
                }
                if unsafe { (py.0.error_matches)(miss.value) } == 0 {
                    return Ok(None);
                }
                py.clear_exception();
                if REQUESTS.with(id, |request| request.expected.is_none()) == Some(true) {
                    let seen = states(py, &store, &keys(&verb, &input))?;
                    REQUESTS.with(id, |request| request.expected = Some(seen));
                }
                let pending = REQUESTS
                    .with(id, |request| request.pending.take())
                    .flatten();
                if let Some(pending) = pending {
                    py.with(&py.unlocked()?, |_| pending.perform(py, id, &variable))?;
                }
            }
            Err("the Keeper write verb did not finish".into())
        })();
        let forget = || {
            variable.method("reset", &[&token])?;
            REQUESTS.remove(id);
            Ok(())
        };
        match reply {
            // The verb's refusal is pending: keep it aside while the request is forgotten.
            Ok(None) => py.preserve_error(forget),
            reply => forget().and(reply),
        }
    })
}

/// `Store._run`: after a repeat, refuse first if a checked item moved.
unsafe extern "C" fn store_run(data: Raw, args: Raw, kwargs: Raw) -> Raw {
    super::batch::invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let original = data.tuple_at(1)?;
        let id = py.request_id(&shared.tuple_at(0)?)?;
        let repeated = id.is_some_and(|id| {
            REQUESTS.with(id, |request| request.expected.is_some()) == Some(true)
        });
        let forwarded = if repeated {
            let store = args.tuple_at(0)?;
            let check = py.arguments(&[&store, &args.tuple_at(4)?, &py.int(id.unwrap_or(0))?])?;
            let verb = py.scoped_callable(&CHECKED, &check)?;
            py.arguments(&[
                &store,
                &args.tuple_at(1)?,
                &args.tuple_at(2)?,
                &args.tuple_at(3)?,
                &verb,
            ])?
        } else {
            args
        };
        let value = unsafe { (py.0.call)(original.value, forwarded.value, kwargs) };
        if value.is_null() {
            return Ok(None);
        }
        py.object(value, "keeper verb result").map(Some)
    })
}

/// The verb body of a repeated request, run only while the checked items stand.
unsafe extern "C" fn checked(data: Raw, args: Raw) -> Raw {
    super::batch::invoke(data, args, |py, data, args| {
        let store = data.tuple_at(0)?;
        let id: i64 = data.tuple_at(2)?.decode_json()?;
        let expected = REQUESTS
            .with(id, |request| request.expected.clone())
            .flatten()
            .unwrap_or_default();
        let keys: Vec<_> = expected.iter().map(|(key, _)| key.clone()).collect();
        for ((key, before), (_, now)) in expected.iter().zip(states(py, &store, &keys)?) {
            if *before != now {
                let message = format!("{key} changed under the transaction");
                return super::delivery::refused(py, "conflict", &message);
            }
        }
        data.tuple_at(1)?
            .call_preserving_error(&[&args.tuple_at(0)?], || Ok(()))
    })
}

/// The Temporal signal follows the commit and ends its verb, so the lock is only given back.
unsafe extern "C" fn signal(data: Raw, args: Raw) -> Raw {
    super::batch::invoke(data, args, |py, data, args| {
        let function = data.tuple_at(1)?;
        let send = || py.call_raw(&function, &args, None).transpose();
        if !py.holds()? {
            return send();
        }
        py.with(&py.unlocked()?, |_| send())
    })
}

/// `PgConnection._control`: a committed attempt must not be repeated.
unsafe extern "C" fn control(data: Raw, args: Raw) -> Raw {
    super::batch::invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let connection = args.tuple_at(0)?;
        let control = args.tuple_at(1)?;
        let value = data
            .tuple_at(1)?
            .call_preserving_error(&[&connection, &control], || Ok(()))?;
        if value.is_some() && py.decode(&control)? == "commit" {
            if let Some(id) = py.request_id(&shared.tuple_at(0)?)? {
                REQUESTS.with(id.abs(), |request| request.committed = true);
            }
        }
        Ok(value)
    })
}
