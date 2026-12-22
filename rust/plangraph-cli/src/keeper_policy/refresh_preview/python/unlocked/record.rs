//! What one write request has started, and the outcome each call replays when the verb repeats.
//! A fetch and a read of a moving ref replay in the order they ran. A read of named objects, a
//! helper, an HTTP read, the decisions document and a fetch of `origin main` happen once per
//! request. Every Python object a request keeps lives in its own
//! dict and list, so the interpreter releases them with the request.
mod activity;
mod callbacks;
mod keys;

use super::super::{MethodCall, MethodDef, Object, Python, Raw, Result};
pub(super) use activity::{fetch_elsewhere, FetchRunning};
pub(super) use callbacks::{read, run};
use keys::Kind;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    ptr,
    sync::Mutex,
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

/// A call to record: its key, and what its success means for earlier reads.
pub(super) struct Call {
    key: String,
    /// The decisions document and HTTP clients: processes inside belong to them.
    read: bool,
    kind: Kind,
    /// Held while a deferred fetch is on its way, for other requests to see.
    running: Option<FetchRunning>,
}

#[derive(Default)]
pub(super) struct Request {
    /// How often this attempt has made each call.
    ran: HashMap<String, usize>,
    /// The call that unwound this attempt; its objects are on the request's pending list.
    pub(super) pending: Option<Call>,
    /// Repository -> keys of the recorded reads of it.
    reads: HashMap<String, Vec<String>>,
    /// Repositories this request has fetched.
    fetched: HashSet<String>,
    /// This attempt committed; repeating it would lose what it reported.
    pub(super) committed: bool,
    forced: bool,
    /// When the request began, on the clock of finished fetches.
    born: u64,
    pub(super) expected: Option<Vec<(String, Value)>>,
}

impl Request {
    pub(super) fn start(&mut self, forced: bool) {
        self.ran.clear();
        self.committed = false;
        self.forced = forced;
    }

    /// Whether the adapter's cooldown on `repository` may stem from a fetch this request
    /// has not seen the result of: one another request deferred.
    pub(super) fn missed_a_fetch(&self, repository: &str) -> bool {
        let repository = keys::canonical(repository);
        !self.fetched.contains(&repository) && fetch_elsewhere(&repository, self.born)
    }
}

/// Requests by id; the id travels in a context variable, so worker threads share it.
pub(super) struct Requests(Mutex<Option<HashMap<i64, Request>>>);

pub(super) static REQUESTS: Requests = Requests(Mutex::new(None));

impl Requests {
    pub(super) fn insert(&self, id: i64) {
        if let Ok(mut all) = self.0.lock() {
            let request = Request {
                born: activity::now(),
                ..Request::default()
            };
            all.get_or_insert_default().insert(id, request);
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
/// objects of the call that unwound it. The id is negative inside a recorded read.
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
        let value = self.arguments(&[&self.integer_of(id)?, outcomes, pending])?;
        variable.method("set", &[&value])
    }

    fn integer_of(&self, value: i64) -> Result<Object<'_>> {
        self.int(value as libc::c_long)
    }

    /// Take the pending exception as its value.
    fn raised(&self) -> Result<Object<'_>> {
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

    fn raise(&self, error: &Object<'_>) -> Result<()> {
        let kind = self.module("builtins")?.method("type", &[error])?;
        unsafe { (self.0.set_exception)(kind.value, error.value) };
        Ok(())
    }
}

/// Run a call now and record its value or exception.
pub(super) fn perform<'py>(
    py: &'py Python,
    variable: &Object<'py>,
    context: &Context<'py>,
    call: &Call,
    function: &Object<'py>,
    args: &Object<'py>,
    kwargs: Raw,
) -> Result<()> {
    let id = context.id.abs();
    let token = call
        .read
        .then(|| py.enter(variable, -id, &context.outcomes, &context.pending))
        .transpose()?;
    let value = function.forward_keywords(args, kwargs);
    let value = value.and_then(|value| match value {
        Some(value) => Ok((false, value)),
        None => Ok((true, py.raised()?)),
    });
    if let Some(token) = token {
        variable.method("reset", &[&token])?;
    }
    let (mut raised, mut value) = value?;
    if let Kind::Fetch { repository, main } = &call.kind {
        let failed_check = raised && {
            let kind = py.module("subprocess")?.attr("CalledProcessError")?;
            py.module("builtins")?
                .method("isinstance", &[&value, &kind])?
                .truth()?
        };
        let code = (!raised || failed_check)
            .then(|| value.attr("returncode"))
            .transpose()?;
        let succeeded = match &code {
            Some(code) => !code.truth()?,
            None => false,
        };
        // A shared fetch keeps only its status; each spelling gets the result it expects.
        if let Some(code) = code.filter(|_| *main) {
            (raised, value) = (false, code);
        }
        if succeeded {
            let stale = REQUESTS
                .with(id, |request| {
                    request.fetched.insert(repository.clone());
                    request.reads.remove(repository).unwrap_or_default()
                })
                .unwrap_or_default();
            let none = py.module("builtins")?.attr("None")?;
            for key in stale {
                context.outcomes.method("pop", &[&py.text(&key)?, &none])?;
            }
        }
    }
    let outcome = py.arguments(&[&py.integer_of(raised.into())?, &value])?;
    context
        .outcomes
        .method("__setitem__", &[&py.text(&call.key)?, &outcome])?;
    if let Kind::Read { repository, .. } = &call.kind {
        REQUESTS.with(id, |request| {
            request
                .reads
                .entry(repository.clone())
                .or_default()
                .push(call.key.clone());
        });
    }
    Ok(())
}

/// Hand a recorded outcome to the caller as the call itself would have; `None` if not recorded.
fn replay<'py>(
    py: &'py Python,
    context: &Context<'py>,
    call: &Call,
    args: &Object<'py>,
    kwargs: Option<&Object<'py>>,
) -> Result<Option<Option<Object<'py>>>> {
    let outcome = context.outcomes.method("get", &[&py.text(&call.key)?])?;
    if !outcome.truth()? {
        return Ok(None);
    }
    let value = outcome.tuple_at(1)?;
    if outcome.tuple_at(0)?.truth()? {
        py.raise(&value)?;
        return Ok(Some(None));
    }
    if !matches!(call.kind, Kind::Fetch { main: true, .. }) {
        return Ok(Some(Some(value)));
    }
    let checked = match kwargs {
        Some(kwargs) => kwargs.method("get", &[&py.text("check")?])?.truth()?,
        None => false,
    };
    let subprocess = py.module("subprocess")?;
    let command = args.tuple_at(0)?;
    if checked && value.truth()? {
        let kind = subprocess.attr("CalledProcessError")?;
        py.raise(&kind.call(&[&value, &command], &[])?)?;
        return Ok(Some(None));
    }
    Ok(Some(Some(
        subprocess
            .attr("CompletedProcess")?
            .call(&[&command, &value], &[])?,
    )))
}

/// Replay, run unlocked, or unwind the verb because the lock is held.
#[allow(clippy::too_many_arguments)]
fn answer<'py>(
    py: &'py Python,
    shared: &Object<'py>,
    context: &Context<'py>,
    call: Call,
    function: &Object<'py>,
    args: &Object<'py>,
    kwargs: Option<&Object<'py>>,
) -> Result<Option<Object<'py>>> {
    let (variable, miss) = (shared.tuple_at(0)?, shared.tuple_at(1)?);
    if let Some(recorded) = replay(py, context, &call, args, kwargs)? {
        return Ok(recorded);
    }
    let raw = kwargs.map_or(ptr::null_mut(), |kwargs| kwargs.value);
    if context.id > 0 && py.holds()? {
        let late = REQUESTS
            .with(context.id, |request| request.committed || request.forced)
            .unwrap_or(true);
        if !late {
            let message = py.text(&call.key)?;
            // An unwound attempt is discarded, so a later call of it is not kept.
            if REQUESTS.with(context.id, |request| request.pending.is_some()) == Some(true) {
                unsafe { (py.0.set_exception)(miss.value, message.value) };
                return Ok(None);
            }
            let mut call = call;
            if let Kind::Fetch { repository, .. } = &call.kind {
                call.running = Some(FetchRunning::new(repository));
            }
            let none = py.module("builtins")?.attr("None")?;
            let entry = py.arguments(&[function, args, kwargs.unwrap_or(&none)])?;
            context.pending.method("append", &[&entry])?;
            REQUESTS.with(context.id, |request| request.pending = Some(call));
            unsafe { (py.0.set_exception)(miss.value, message.value) };
            return Ok(None);
        }
        eprintln!("keeper: call_under_request_lock read={}", call.read);
    }
    perform(py, &variable, context, &call, function, args, raw)?;
    Ok(replay(py, context, &call, args, kwargs)?.flatten())
}
