//! Run the reads of a write request without the request lock.
//! A git, gh, helper or HTTP read that would start under the lock unwinds the whole verb, runs
//! without the lock, and the verb starts again with the recorded outcome, so every check still
//! runs in one hold.
mod record;
#[cfg(test)]
mod tests;

use super::{batch::method, Object, Python, Raw, Result};
use record::{keywords, Request, REQUESTS};
use serde_json::{json, Value};
use std::{
    sync::atomic::{AtomicI64, AtomicUsize, Ordering},
    time::{Duration, Instant},
};

static WRITE: super::MethodDef = method(c"native_unlocked_write", write);
static RUN: super::MethodDef = keywords(c"native_recorded_run", record::run);
static READ: super::MethodDef = keywords(c"native_recorded_read", record::read);
static PINNED: super::MethodDef = keywords(c"native_pinned_decisions", record::pinned);
static STORE_RUN: super::MethodDef = keywords(c"native_checked_run", store_run);
static CHECKED: super::MethodDef = method(c"native_checked_verb", checked);
static CONTROL: super::MethodDef = method(c"native_transaction_seen", control);
static WAIT: super::MethodDef = keywords(c"native_bounded_wait", record::wait);
static KILL: super::MethodDef = keywords(c"native_noted_kill", record::kill);
static NEXT: AtomicI64 = AtomicI64::new(1);
/// How many reads one request may defer; one that needs another is asked to retry, as is one
/// whose deferred reads together take longer than the handler's `claim_preflight_s`.
static READS: AtomicUsize = AtomicUsize::new(1024);
/// The retry answer the Keeper gives a request that lost the race for its database.
const BUSY: &str = "keeper database is busy";

impl Python {
    /// Install the recorder; the daemon does this before it listens.
    pub(in super::super) fn bind_unlocked_reads(&self) -> Result<()> {
        let builtins = self.module("builtins")?;
        let none = builtins.attr("None")?;
        // Threads that never ran a write request must read `None`, not raise.
        let context = self.module("contextvars")?.attr("ContextVar")?;
        let variable = |name| context.call(&[&self.text(name)?], &[("default", &none)]);
        let requests = variable("keeper_request_reads")?;
        let commits = variable("keeper_decisions_commit")?;
        let class = |name: &str, base| {
            builtins.method(
                "type",
                &[
                    &self.text(name)?,
                    &self.arguments(&[&builtins.attr(base)?])?,
                    &self.dict()?,
                ],
            )
        };
        let miss = class("KeeperReadUnderLock", "BaseException")?;
        super::QUIET_ERROR.store(miss.value, Ordering::Relaxed);
        // The last is one lock per repository for the git adapter readers.
        let shared = self.arguments(&[&requests, &miss, &commits, &self.dict()?])?;
        let subprocess = self.module("subprocess")?;
        let run = self.arguments(&[&shared, &subprocess.attr("run")?])?;
        subprocess.set("run", &self.scoped_callable(&RUN, &run)?)?;
        let decisions = self.module("plangraph.keeper.evidence_decisions")?;
        let document = class("DecisionsDocument", "str")?;
        decisions.set("DecisionsDocument", &document)?;
        let adapter = decisions.attr("DecisionsAdapter")?;
        let pinned = self.arguments(&[&commits, &adapter.attr("_read_document")?, &document])?;
        let pinned = self.scoped_callable(&PINNED, &pinned)?;
        let read = self.arguments(&[&shared, &pinned, &self.text(record::DECISIONS)?])?;
        let partial = self.module("functools")?.attr("partialmethod")?;
        // `partialmethod` passes the instance, or a committed read view, first.
        let install = |owner: &Object<'_>, name: &str, definition, payload: &Object<'_>| {
            let native = self.scoped_callable(definition, payload)?;
            owner.set(name, &partial.call(&[&native], &[])?)
        };
        install(&adapter, "_read_document", &READ, &read)?;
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
                "commit_exists",
                record::GIT,
                &READ,
            ),
            (
                "plangraph.keeper.evidence_git",
                "GitAdapter",
                "merge_commit_of",
                "merge",
                &READ,
            ),
            (
                "plangraph.keeper.evidence_git",
                "GitAdapter",
                "trailers",
                "trailers",
                &READ,
            ),
            (
                "plangraph.keeper.evidence_git",
                "GitAdapter",
                "writer_trailers",
                "writers",
                &READ,
            ),
            (
                "plangraph.keeper.evidence_git",
                "GitAdapter",
                "is_ancestor",
                record::GIT,
                &READ,
            ),
            (
                "plangraph.keeper.api",
                "KeeperHandler",
                "_request_write",
                "write",
                &WRITE,
            ),
            (
                "plangraph.keeper.store",
                "Store",
                "_landed_writer_families",
                record::FAMILIES,
                &READ,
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
            install(&owner, name, definition, &payload)?;
        }
        // What a reader starts with `Popen` ends with the request's time too.
        let process = subprocess.attr("Popen")?;
        for (name, position) in [("wait", 1), ("communicate", 2)] {
            let original = process.attr(name)?;
            let payload = self.arguments(&[&shared, &original, &self.int(position)?])?;
            install(&process, name, &WAIT, &payload)?;
        }
        let killed = self.arguments(&[&shared, &process.attr("kill")?])?;
        install(&process, "kill", &KILL, &killed)?;
        // The one git-only module function: `_landing_floor` reads a merge's commits with it,
        // three processes a commit. `trailer_candidates` rebuilds the original from its code.
        let sources = self.module("plangraph.keeper.context_sources")?;
        let original = sources.attr("plan_item_commits")?;
        sources.set("_plan_item_commits", &original)?;
        let label = self.text(record::PLAN)?;
        let payload = self.arguments(&[&shared, &original, &label])?;
        sources.set("plan_item_commits", &self.scoped_callable(&READ, &payload)?)?;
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

/// `[epoch, state]` of each key as the store holds it now; `None` leaves the store's own
/// exception pending, so a lost connection stays one.
fn states(
    py: &Python,
    store: &Object<'_>,
    keys: &[String],
) -> Result<Option<Vec<(String, Value)>>> {
    let mut states = Vec::new();
    for key in keys {
        let resolve = store.attr("resolve_key")?;
        let Some(resolved) = resolve.call_preserving_error(&[&py.text(key)?], || Ok(()))? else {
            return Ok(None);
        };
        let look = store.attr("_item")?;
        let Some(item) = look.call_preserving_error(&[&resolved], || Ok(()))? else {
            return Ok(None);
        };
        let state = if item.truth()? {
            let item: Value = item.decode_json()?;
            json!([item["epoch"], item["state"]])
        } else {
            Value::Null
        };
        states.push((key.clone(), state));
    }
    Ok(Some(states))
}

/// The `ConnectionLost` an unwound attempt ends with, if its database session is gone: its own
/// exception, or one for a loss that another layer rewrote.
fn lost<'py>(
    py: &'py Python,
    store: &Object<'py>,
    raised: Option<Object<'py>>,
) -> Result<Option<Object<'py>>> {
    let kind = py
        .module("plangraph.keeper.errors")?
        .attr("ConnectionLost")?;
    if let Some(raised) = raised {
        let own = py
            .module("builtins")?
            .method("isinstance", &[&raised, &kind])?;
        if own.truth()? {
            return Ok(Some(raised));
        }
    }
    if store.attr_or_none("conn")?.attr_or_none("lost")?.truth()? {
        return kind.call(&[], &[]).map(Some);
    }
    Ok(None)
}

/// `KeeperHandler._request_write`, repeated until the verb made no new call under the lock.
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
            let budget: f64 = store.attr("claim_preflight_s")?.decode_json()?;
            let budget = Duration::try_from_secs_f64(budget)
                .map_err(|_| "invalid Keeper claim_preflight_s")?;
            let mut spent = Duration::ZERO;
            let retry = |attempt, spent: Duration| {
                let seconds = spent.as_secs_f64();
                eprintln!(
                    "keeper: unlocked_reads verb={verb} retry_after={attempt} read_s={seconds:.3}"
                );
                super::delivery::refused(py, "conflict", BUSY)
            };
            for attempt in 1.. {
                REQUESTS.with(id, Request::start);
                // The route may edit its body, so each attempt receives its own.
                let fresh = copy.call(&[&body], &[])?;
                let call = py.arguments(&[
                    &handler,
                    &name,
                    &fresh,
                    &args.tuple_at(3)?,
                    &args.tuple_at(4)?,
                ])?;
                let value = original.forward_keywords(&call, std::ptr::null_mut())?;
                // The unwind signal may reach here rewritten by a native layer, or be
                // swallowed; the request's own record says whether the attempt counts.
                if REQUESTS.with(id, |request| request.pending.is_some()) != Some(true) {
                    if value.is_some() && attempt > 1 {
                        eprintln!("keeper: unlocked_reads verb={verb} attempts={attempt}");
                    }
                    return Ok(value);
                }
                let raised = match value {
                    Some(_) => None,
                    None => Some(py.raised()?),
                };
                if let Some(lost) = lost(py, &store, raised)? {
                    py.raise(&lost)?;
                    return Ok(None);
                }
                if attempt > READS.load(Ordering::Relaxed) {
                    return retry(attempt, spent);
                }
                if REQUESTS.with(id, |request| request.expected.is_none()) == Some(true) {
                    let Some(seen) = states(py, &store, &keys(&verb, &input))? else {
                        return Ok(None);
                    };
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
                    let left = budget.saturating_sub(spent);
                    py.with(&py.unlocked()?, |_| {
                        let started = Instant::now();
                        REQUESTS.with(id, |request| request.deadline = Some(started + left));
                        let performed = record::perform(
                            py,
                            &shared,
                            &context,
                            &unrecorded,
                            &function,
                            &arguments,
                            named,
                        );
                        REQUESTS.with(id, |request| request.deadline = None);
                        spent += started.elapsed();
                        performed
                    })?;
                    if spent >= budget {
                        return retry(attempt, spent);
                    }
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
        let Some(current) = states(py, &store, &keys)? else {
            return Ok(None);
        };
        for ((key, before), (_, now)) in expected.iter().zip(current) {
            if *before != now {
                let message = format!("{key} changed under the transaction");
                return super::delivery::refused(py, "conflict", &message);
            }
        }
        data.tuple_at(1)?
            .forward_keywords(&args, std::ptr::null_mut())
    })
}

/// `PgConnection._control`: note the request's transaction; an unwound attempt does not commit.
unsafe extern "C" fn control(data: Raw, args: Raw) -> Raw {
    super::batch::invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let Some(context) = py.context(&shared.tuple_at(0)?)? else {
            return data
                .tuple_at(1)?
                .forward_keywords(&args, std::ptr::null_mut());
        };
        let step = py.decode(&args.tuple_at(1)?)?;
        if step == "commit"
            && REQUESTS.with(context.id, |request| request.pending.is_some()) == Some(true)
        {
            let message = py.text("an unwound attempt does not commit")?;
            unsafe { (py.0.set_exception)(shared.tuple_at(1)?.value, message.value) };
            return Ok(None);
        }
        let value = data
            .tuple_at(1)?
            .forward_keywords(&args, std::ptr::null_mut())?;
        if value.is_some() {
            REQUESTS.with(context.id, |request| {
                request.open = step == "begin";
                request.committed |= step == "commit";
            });
        }
        Ok(value)
    })
}
