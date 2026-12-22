//! The deferred calls of one write request and the answers the verb gets when it repeats.
//! An answer goes only to the identical call, once per attempt, except that the protected
//! decisions reader reads its document once for the request. A fetch that runs drops the older
//! answers of its repository; that the fetch has run stays, so no call fetches twice.
//! Recorded are the calls that had to leave the lock, and fetches and fetching readers made
//! outside it. Every Python object a request keeps lives in its own dict and list.
mod callbacks;
mod keys;

use super::super::{MethodCall, MethodDef, Object, Python, Raw, Result};
pub(super) use callbacks::{kill, pinned, read, run, wait};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    ptr,
    sync::Mutex,
    time::Instant,
};

pub(super) const fn keywords(
    name: &'static std::ffi::CStr,
    call: unsafe extern "C" fn(Raw, Raw, Raw) -> Raw,
) -> MethodDef {
    MethodDef {
        name: name.as_ptr(),
        call: MethodCall { keywords: call },
        flags: 0x0001 | 0x0002, // METH_VARARGS | METH_KEYWORDS
        doc: std::ptr::null(),
    }
}

/// A process the Keeper starts itself.
pub(super) const RUN: &str = "run";
/// A git adapter reader that fetches when its first look finds nothing: its argument is the
/// repository.
pub(super) const GIT: &str = "git";
/// `plan_item_commits`, which may fetch as well and names the project.
pub(super) const PLAN: &str = "plan";
/// The store's scan of the writers of an item's landed commits; it names the item.
pub(super) const FAMILIES: &str = "families";
/// The protected decisions reader: one own read serves the request.
pub(super) const DECISIONS: &str = "decisions";

/// A deferred call: its identity and the kind of reader that made it.
pub(super) struct Call {
    key: String,
    label: String,
}

#[derive(Default)]
pub(super) struct Request {
    /// How often this attempt has made each call under the lock.
    ran: HashMap<String, usize>,
    /// The call that unwound this attempt; its objects are on the request's pending list.
    pub(super) pending: Option<Call>,
    /// This attempt has a transaction open.
    pub(super) open: bool,
    /// This attempt committed; repeating it would lose what it reported.
    pub(super) committed: bool,
    pub(super) expected: Option<Vec<(String, Value)>>,
    /// The key of each answer a fetch can make old, and the repository it was read from, where
    /// that is known. A fetch is not one of them.
    answers: Vec<(String, Option<PathBuf>)>,
    /// The key of the reader being run: its fetches are recorded under it.
    reading: Option<String>,
    /// When the processes of the deferred read being run must have ended.
    pub(super) deadline: Option<Instant>,
}

impl Request {
    pub(super) fn start(&mut self) {
        self.ran.clear();
        self.open = false;
        self.committed = false;
    }

    /// Note a fetch of `repository`; returns the keys of the answers it makes old.
    fn fetch(&mut self, repository: &Path) -> Vec<String> {
        let mut old = Vec::new();
        self.answers.retain(|(key, source)| {
            let stays = source.as_deref().is_some_and(|source| source != repository);
            if !stays {
                old.push(key.clone());
            }
            stays
        });
        old
    }
}

/// Requests by id; the id travels in a context variable, so worker threads share it.
pub(super) struct Requests(Mutex<Option<HashMap<i64, Request>>>);

pub(super) static REQUESTS: Requests = Requests(Mutex::new(None));

impl Requests {
    pub(super) fn insert(&self, id: i64) {
        if let Ok(mut all) = self.0.lock() {
            all.get_or_insert_default().insert(id, Request::default());
        }
    }

    /// Run a short step on one request; `work` must not call into Python.
    pub(super) fn with<T>(&self, id: i64, work: impl FnOnce(&mut Request) -> T) -> Option<T> {
        self.0.lock().ok()?.as_mut()?.get_mut(&id).map(work)
    }

    pub(super) fn remove(&self, id: i64) {
        if let Ok(mut all) = self.0.lock() {
            all.as_mut().and_then(|all| all.remove(&id));
        }
    }
}

/// The write request a context belongs to: its id, outcomes (key -> raised, value) and the
/// objects of the call that unwound it.
pub(super) struct Context<'py> {
    pub(super) id: i64,
    pub(super) outcomes: Object<'py>,
    pub(super) pending: Object<'py>,
}

impl Python {
    /// The write request this context belongs to; `None` outside one.
    pub(super) fn context<'py>(&'py self, variable: &Object<'py>) -> Result<Option<Context<'py>>> {
        let value = variable.method("get", &[])?;
        if !value.truth()? {
            return Ok(None);
        }
        Ok(Some(Context {
            id: value.tuple_at(0)?.decode_json()?,
            outcomes: value.tuple_at(1)?,
            pending: value.tuple_at(2)?,
        }))
    }

    /// Set the request of this context; the token restores the previous one.
    pub(super) fn enter<'py>(
        &'py self,
        variable: &Object<'py>,
        id: i64,
        outcomes: &Object<'py>,
        pending: &Object<'py>,
    ) -> Result<Object<'py>> {
        let id = self.int(id as libc::c_long)?;
        let value = self.arguments(&[&id, outcomes, pending])?;
        variable.method("set", &[&value])
    }

    /// Take the pending exception as its value.
    pub(super) fn raised(&self) -> Result<Object<'_>> {
        let (mut kind, mut error, mut trace) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        unsafe {
            (self.0.fetch_error)(&mut kind, &mut error, &mut trace);
            (self.0.normalize_error)(&mut kind, &mut error, &mut trace);
            for object in [kind, trace] {
                if !object.is_null() {
                    (self.0.decref)(object);
                }
            }
        }
        self.object(error, "recorded exception")
    }

    pub(super) fn raise(&self, error: &Object<'_>) -> Result<()> {
        let kind = self.module("builtins")?.method("type", &[error])?;
        unsafe { (self.0.set_exception)(kind.value, error.value) };
        Ok(())
    }
}

/// Drop the answers a fetch of `repository` made old; they are read again.
fn forget(py: &Python, context: &Context<'_>, repository: &Path) -> Result<()> {
    let old = REQUESTS.with(context.id.abs(), |request| request.fetch(repository));
    let none = py.module("builtins")?.attr("None")?;
    for key in old.unwrap_or_default() {
        context.outcomes.method("pop", &[&py.text(&key)?, &none])?;
    }
    Ok(())
}

/// Record how the call `key` ended.
fn keep(
    py: &Python,
    context: &Context<'_>,
    key: &str,
    raised: bool,
    value: &Object<'_>,
) -> Result<()> {
    let outcome = py.arguments(&[&py.int(raised.into())?, value])?;
    context
        .outcomes
        .method("__setitem__", &[&py.text(key)?, &outcome])?;
    Ok(())
}

/// How long past the request's time the ref-refresh helper may take to end its own Git and
/// report: killing it first would leave that Git running.
const HELPER_GRACE: f64 = 5.0;

/// The seconds the processes of the request's deferred read have left.
fn left(id: i64) -> Option<f64> {
    let deadline = REQUESTS.with(id.abs(), |request| request.deadline);
    let deadline = deadline.flatten()?;
    Some(
        deadline
            .saturating_duration_since(Instant::now())
            .as_secs_f64(),
    )
}

/// `given` seconds, or `limit` where that is less or nothing is given.
fn at_most<'py>(py: &'py Python, given: &Object<'py>, limit: f64) -> Result<Object<'py>> {
    let builtins = py.module("builtins")?;
    let limit = py.json(&limit)?;
    if given.value == builtins.attr("None")?.value {
        return Ok(limit);
    }
    builtins.method("min", &[given, &limit])
}

/// A copy of the keywords of a call, to change.
fn copied<'py>(py: &'py Python, kwargs: Raw) -> Result<Object<'py>> {
    let keywords = py.dict()?;
    if !kwargs.is_null() {
        unsafe { (py.0.incref)(kwargs) };
        let given = py.object(kwargs, "keyword arguments")?;
        keywords.method("update", &[&given])?;
    }
    Ok(keywords)
}

/// Start a process. Within a deferred read it gets no more time than the request has left, and
/// none is started once that is spent. The ref-refresh helper starts its Git apart from itself,
/// so it gets that limit in its input.
fn bounded<'py>(
    py: &'py Python,
    id: i64,
    function: &Object<'py>,
    args: &Object<'py>,
    kwargs: Raw,
) -> Result<Option<Object<'py>>> {
    let Some(left) = left(id) else {
        return function.forward_keywords(args, kwargs);
    };
    if left <= 0.0 {
        let kind = py.module("subprocess")?.attr("TimeoutExpired")?;
        let error = kind.call(&[&args.tuple_at(0)?, &py.int(0)?], &[])?;
        py.raise(&error)?;
        return Ok(None);
    }
    let keywords = copied(py, kwargs)?;
    let mut limit = left;
    if keys::refreshes(&keys::words(args)?) {
        let name = py.text("input")?;
        let input = keywords.method("get", &[&name])?;
        let mut request: Value =
            serde_json::from_str(&py.decode(&input)?).map_err(|_| "invalid ref-refresh input")?;
        let own = request["timeout"].as_f64().unwrap_or(left);
        request["timeout"] = own.min(left).into();
        keywords.method("__setitem__", &[&name, &py.text(&request.to_string())?])?;
        limit += HELPER_GRACE;
    }
    let name = py.text("timeout")?;
    let given = keywords.method("get", &[&name])?;
    keywords.method("__setitem__", &[&name, &at_most(py, &given, limit)?])?;
    // The limit is in the keywords now; the waits inside this call keep to them.
    let deadline = REQUESTS.with(id.abs(), |request| request.deadline.take());
    let value = function.forward_keywords(args, keywords.value);
    REQUESTS.with(id.abs(), |request| request.deadline = deadline.flatten());
    value
}

/// A fetch of the reader being run: run it once for the request and note it, or end as it did.
fn fetch_once<'py>(
    py: &'py Python,
    context: &Context<'py>,
    identity: &str,
    repository: &Path,
    start: impl FnOnce() -> Result<Option<Object<'py>>>,
) -> Result<Option<Object<'py>>> {
    let reading = REQUESTS.with(context.id.abs(), |request| request.reading.clone());
    let key = format!("fetch {} {identity}", reading.flatten().unwrap_or_default());
    if let Some(recorded) = replay(py, context, RUN, &key)? {
        return Ok(recorded);
    }
    let (raised, value) = match start()? {
        Some(value) => (false, value),
        None => (true, py.raised()?),
    };
    forget(py, context, repository)?;
    keep(py, context, &key, raised, &value)?;
    if raised {
        py.raise(&value)?;
        return Ok(None);
    }
    Ok(Some(value))
}

/// Run a call, outside the request lock, and record what it did.
pub(super) fn perform<'py>(
    py: &'py Python,
    shared: &Object<'py>,
    context: &Context<'py>,
    call: &Call,
    function: &Object<'py>,
    args: &Object<'py>,
    kwargs: Raw,
) -> Result<()> {
    let (repository, fetch) = keys::reads(py, &call.label, args, kwargs)?;
    // What a reader starts belongs to it: the sign of the id says so.
    let variable = shared.tuple_at(0)?;
    let inside = (call.label != RUN)
        .then(|| {
            REQUESTS.with(context.id, |request| {
                request.reading = Some(call.key.clone())
            });
            py.enter(&variable, -context.id, &context.outcomes, &context.pending)
        })
        .transpose()?;
    // A fetching git reader fetches at most once per cooldown: one that meets another request's
    // fetch waits for it, as it did when the request lock ordered them.
    let named = match call.label == GIT || call.label == PLAN {
        true => keys::named(py, &call.label, args)?,
        false => None,
    };
    let gate = named
        .map(|named| {
            let repository = py.module("builtins")?.method("str", &[&named])?;
            let fresh = py.module("threading")?.method("Lock", &[])?;
            let gate = shared
                .tuple_at(3)?
                .method("setdefault", &[&repository, &fresh])?;
            gate.method("acquire", &[])?;
            Ok::<_, String>(gate)
        })
        .transpose()?;
    let started = match call.label == RUN {
        true => bounded(py, context.id, function, args, kwargs),
        false => function.forward_keywords(args, kwargs),
    };
    let outcome = started.and_then(|value| match value {
        Some(value) => Ok((false, value)),
        None => Ok((true, py.raised()?)),
    });
    if let Some(gate) = gate {
        gate.method("release", &[])?;
    }
    if let Some(token) = inside {
        variable.method("reset", &[&token])?;
    }
    let (raised, value) = outcome?;
    if let Some(repository) = repository.as_deref().filter(|_| fetch) {
        forget(py, context, repository)?;
    }
    keep(py, context, &call.key, raised, &value)?;
    // A fetch says only that it ran, and an HTTP read is of no repository: both stay.
    if !fetch && !matches!(call.label.as_str(), "forgejo" | "semaphore") {
        REQUESTS.with(context.id, |request| {
            request.answers.push((call.key.clone(), repository));
        });
    }
    Ok(())
}

/// A call as Python made it: the callable, its arguments and its keywords.
type Invocation<'a, 'py> = (&'a Object<'py>, &'a Object<'py>, Option<&'a Object<'py>>);

/// The recorded outcome of `key`, as the call itself would have ended; `None` if there is none.
fn replay<'py>(
    py: &'py Python,
    context: &Context<'py>,
    label: &str,
    key: &str,
) -> Result<Option<Option<Object<'py>>>> {
    let outcome = context.outcomes.method("get", &[&py.text(key)?])?;
    if !outcome.truth()? {
        return Ok(None);
    }
    let value = outcome.tuple_at(1)?;
    if outcome.tuple_at(0)?.truth()? {
        py.raise(&value)?;
        return Ok(Some(None));
    }
    // A reader hands out containers its caller may change.
    Ok(Some(match label {
        RUN => Some(value),
        _ => Some(py.module("copy")?.method("deepcopy", &[&value])?),
    }))
}

/// Answer a recorded call: hand back what the identical call did; else run it here when the
/// request lock is free, or unwind the verb so that it runs without the lock. `once` marks the
/// read that serves the whole request.
fn answer<'py>(
    py: &'py Python,
    shared: &Object<'py>,
    context: &Context<'py>,
    (label, identity, once): (&str, &str, bool),
    (function, args, kwargs): Invocation<'_, 'py>,
) -> Result<Option<Object<'py>>> {
    // An answer is used once, so each repeat of a call in the verb is its own read.
    let occurrence = REQUESTS
        .with(context.id, |request| {
            let count = request.ran.entry(identity.to_owned()).or_default();
            *count += usize::from(!once || *count == 0);
            *count
        })
        .unwrap_or(0);
    let key = format!("{occurrence} {identity}");
    if let Some(recorded) = replay(py, context, label, &key)? {
        return Ok(recorded);
    }
    let raw = kwargs.map_or(ptr::null_mut(), |kwargs| kwargs.value);
    if !py.holds()? {
        let call = Call {
            key,
            label: label.to_owned(),
        };
        perform(py, shared, context, &call, function, args, raw)?;
        return Ok(replay(py, context, label, &call.key)?.flatten());
    }
    let (committed, open) = REQUESTS
        .with(context.id, |request| (request.committed, request.open))
        .unwrap_or_default();
    if committed {
        // A repeat would lose what was committed, so the call gives the lock back where it
        // stands; an open transaction cannot wait without it.
        if open {
            return super::super::delivery::refused(py, "conflict", super::BUSY);
        }
        let none = py.module("builtins")?.attr("None")?;
        let manager = py.unlocked()?;
        manager.method("__enter__", &[])?;
        // Nothing may touch the interpreter before a failure of the read is saved.
        let value = function.forward_keywords(args, raw)?;
        let leave = || {
            manager.method("__exit__", &[&none, &none, &none])?;
            Ok(())
        };
        return match value {
            Some(value) => leave().map(|()| Some(value)),
            None => py.preserve_error(leave),
        };
    }
    // Only the first call of an attempt is kept: the attempt is discarded with it.
    let first = REQUESTS.with(context.id, |request| {
        let first = request.pending.is_none();
        if first {
            request.pending = Some(Call {
                key,
                label: label.to_owned(),
            });
        }
        first
    });
    if first == Some(true) {
        let none = py.module("builtins")?.attr("None")?;
        let entry = py.arguments(&[function, args, kwargs.unwrap_or(&none)])?;
        context.pending.method("append", &[&entry])?;
    }
    let miss = shared.tuple_at(1)?;
    let message = py.text("a read under the request lock")?;
    unsafe { (py.0.set_exception)(miss.value, message.value) };
    Ok(None)
}
