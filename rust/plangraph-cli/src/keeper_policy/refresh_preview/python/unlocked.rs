//! Run the reads of a write request without the request lock.
//! A git, gh, helper or HTTP read that would start under the lock unwinds the whole verb, runs
//! without the lock, and the verb starts again with the recorded outcome, so every check still
//! runs in one hold. Calls that change something outside the Keeper stay where they are.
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
static FETCH_DUE: super::MethodDef = method(c"native_request_fetch_due", fetch_due);
static NEXT: AtomicI64 = AtomicI64::new(1);
/// Past this many repeats the call runs under the lock, so a busy keeper still finishes.
const ATTEMPTS: usize = 64;

impl Python {
    /// Install the recorder; the daemon does this before it listens.
    pub(in super::super) fn bind_unlocked_reads(&self) -> Result<()> {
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
        super::QUIET_ERROR.store(miss.value, Ordering::Relaxed);
        let shared = self.arguments(&[&variable, &miss])?;
        let subprocess = self.module("subprocess")?;
        let run = self.arguments(&[&shared, &subprocess.attr("run")?])?;
        subprocess.set("run", &self.scoped_callable(&RUN, &run)?)?;
        let decisions = self.module("plangraph.keeper.evidence_decisions")?;
        let read = self.arguments(&[
            &shared,
            &decisions.attr("read_decisions_origin")?,
            &self.text("decisions")?,
        ])?;
        decisions.set(
            "read_decisions_origin",
            &self.scoped_callable(&READ, &read)?,
        )?;
        for (module, class, name, label, definition) in [
            (
                "plangraph.keeper.evidence_forgejo",
                "ForgejoStatusAdapter",
                "_get",
                "forgejo",
                &READ,
            ),
            (
                "plangraph.keeper.evidence_semaphore",
                "SemaphoreAdapter",
                "get",
                "semaphore",
                &READ,
            ),
            (
                "plangraph.keeper.evidence_git",
                "GitAdapter",
                "_maybe_fetch",
                "fetch",
                &FETCH_DUE,
            ),
            (
                "plangraph.keeper.api",
                "KeeperHandler",
                "_request_write",
                "write",
                &WRITE,
            ),
            ("plangraph.keeper.store", "Store", "_run", "run", &STORE_RUN),
            (
                "plangraph.keeper.db_pg",
                "PgConnection",
                "_control",
                "control",
                &CONTROL,
            ),
        ] {
            let owner = self.module(module)?.attr(class)?;
            let payload = self.arguments(&[&shared, &owner.attr(name)?, &self.text(label)?])?;
            let native = self.scoped_callable(definition, &payload)?;
            // `partialmethod` passes the instance, or a committed read view, first.
            let descriptor = self.module("functools")?.attr("partialmethod")?;
            owner.set(name, &descriptor.call(&[&native], &[])?)?;
        }
        Ok(())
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

/// Verbs that stay in one hold: `phase_finish` pushes and merges under its own repository lock,
/// and a `close_merged_auto` refresh control runs its own unlocked pass on fresh repositories.
fn stays_locked(verb: &str, body: &Value) -> bool {
    verb == "phase_finish" || verb == "close_merged_auto" && body.get("refresh").is_some()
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

/// `KeeperHandler._request_write`, repeated until the verb ran without starting a call.
unsafe extern "C" fn write(data: Raw, args: Raw) -> Raw {
    super::batch::invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let variable = shared.tuple_at(0)?;
        let original = data.tuple_at(1)?;
        let handler = args.tuple_at(0)?;
        let name = args.tuple_at(1)?;
        let body = args.tuple_at(2)?;
        let verb = py.decode(&name)?;
        let input: Value = body.decode_json().unwrap_or(Value::Null);
        if !py.holds()? || stays_locked(&verb, &input) {
            return original.forward_keywords(&args, std::ptr::null_mut());
        }
        let store = handler.attr("server")?.attr("store")?;
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let builtins = py.module("builtins")?;
        let outcomes = py.dict()?;
        let pending = builtins.method("list", &[])?;
        REQUESTS.insert(id);
        let token = py.enter(&variable, id, &outcomes, &pending)?;
        let context = record::Context {
            id,
            outcomes,
            pending,
        };
        let reply = (|| {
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
                let value = original.forward_keywords(&call, std::ptr::null_mut());
                // The unwind signal may reach here rewritten by a native layer, or be
                // swallowed; the request's own record says whether the attempt counts.
                if REQUESTS.with(id, |request| request.pending.is_some()) != Some(true) {
                    let value = value?;
                    if value.is_some() && attempt > 1 {
                        eprintln!("keeper: unlocked_reads verb={verb} attempts={attempt}");
                    }
                    return Ok(value);
                }
                drop(value);
                py.clear_exception();
                if REQUESTS.with(id, |request| request.expected.is_none()) == Some(true) {
                    let seen = states(py, &store, &keys(&verb, &input))?;
                    REQUESTS.with(id, |request| request.expected = Some(seen));
                }
                if let Some(unrecorded) = REQUESTS
                    .with(id, |request| request.pending.take())
                    .flatten()
                {
                    let entry = context.pending.method("pop", &[])?;
                    let (function, arguments, named) =
                        (entry.tuple_at(0)?, entry.tuple_at(1)?, entry.tuple_at(2)?);
                    let named = if named.truth()? {
                        named.value
                    } else {
                        std::ptr::null_mut()
                    };
                    py.with(&py.unlocked()?, |_| {
                        record::perform(
                            py,
                            &variable,
                            &context,
                            &unrecorded,
                            &function,
                            &arguments,
                            named,
                        )
                    })?;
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
        let repeated = py.context(&shared.tuple_at(0)?)?.filter(|context| {
            REQUESTS.with(context.id, |request| request.expected.is_some()) == Some(true)
        });
        let Some(context) = repeated else {
            return original.forward_keywords(&args, kwargs);
        };
        let store = args.tuple_at(0)?;
        let check = py.arguments(&[&store, &args.tuple_at(4)?, &py.int(context.id as _)?])?;
        let verb = py.scoped_callable(&CHECKED, &check)?;
        let checked = py.arguments(&[
            &store,
            &args.tuple_at(1)?,
            &args.tuple_at(2)?,
            &args.tuple_at(3)?,
            &verb,
        ])?;
        original.forward_keywords(&checked, kwargs)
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
            .forward_keywords(&args, std::ptr::null_mut())
    })
}

/// `GitAdapter._maybe_fetch`: the cooldown does not hold back a request that meets a fetch
/// another request deferred, since that one may still be on its way.
unsafe extern "C" fn fetch_due(data: Raw, args: Raw) -> Raw {
    super::batch::invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let original = data.tuple_at(1)?;
        if let Some(context) = py.context(&shared.tuple_at(0)?)? {
            let adapter = args.tuple_at(0)?;
            let repository = py
                .module("builtins")?
                .method("str", &[&args.tuple_at(1)?])?;
            let path = py.decode(&repository)?;
            let missed = REQUESTS
                .with(context.id.abs(), |request| request.missed_a_fetch(&path))
                .unwrap_or(false);
            if missed {
                let none = py.module("builtins")?.attr("None")?;
                adapter
                    .attr("_last_fetch")?
                    .method("pop", &[&repository, &none])?;
            }
        }
        original.forward_keywords(&args, std::ptr::null_mut())
    })
}

/// `PgConnection._control`: a committed attempt must not be repeated.
unsafe extern "C" fn control(data: Raw, args: Raw) -> Raw {
    super::batch::invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let context = py.context(&shared.tuple_at(0)?)?;
        let commits = context.is_some() && py.decode(&args.tuple_at(1)?)? == "commit";
        if let Some(context) = context.as_ref().filter(|_| commits) {
            let unwound = REQUESTS.with(context.id.abs(), |request| request.pending.is_some());
            if unwound == Some(true) {
                let message = py.text("an unwound attempt does not commit")?;
                unsafe { (py.0.set_exception)(shared.tuple_at(1)?.value, message.value) };
                return Ok(None);
            }
        }
        let value = data
            .tuple_at(1)?
            .forward_keywords(&args, std::ptr::null_mut())?;
        if let Some(context) = context.filter(|_| commits && value.is_some()) {
            REQUESTS.with(context.id.abs(), |request| request.committed = true);
        }
        Ok(value)
    })
}
