//! What one write request has started, and the outcome each call replays when the verb repeats.
//! A process replays in the order it was run; an HTTP read, the decisions document and a fetch of
//! `origin main` happen once per request. Nothing is kept after the request.
mod keys;

use super::super::{batch::invoke, MethodCall, MethodDef, Object, Python, Raw, Result};
use keys::{main_fetch, process_key};
use serde_json::Value;
use std::{collections::HashMap, sync::Mutex};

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

/// One owned Python reference kept between callbacks; only touched with the interpreter lock.
struct Kept(Raw);
// SAFETY: the pointer is an owned reference; every use and release holds the interpreter lock.
unsafe impl Send for Kept {}

/// A call that would have started under the request lock.
pub(super) struct Pending {
    key: String,
    read: bool,
    function: Kept,
    args: Kept,
    kwargs: Option<Kept>,
}

#[derive(Default)]
pub(super) struct Request {
    /// Key -> (raised, returned value or exception).
    outcomes: HashMap<String, (bool, Kept)>,
    /// How often this attempt has run each process.
    ran: HashMap<String, usize>,
    pub(super) pending: Option<Pending>,
    /// This attempt committed; repeating it would lose what it reported.
    pub(super) committed: bool,
    forced: bool,
    pub(super) expected: Option<Vec<(String, Value)>>,
}

impl Request {
    pub(super) fn start(&mut self, forced: bool) {
        self.ran.clear();
        self.committed = false;
        self.forced = forced;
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

    /// Forget a request. Its references are released by the caller's interpreter.
    pub(super) fn remove(&self, id: i64) {
        let request = self
            .0
            .lock()
            .ok()
            .and_then(|mut all| all.as_mut()?.remove(&id));
        if let Some(request) = request {
            request.release();
        }
    }
}

impl Request {
    fn release(self) {
        let Some(api) = super::super::CALLBACK_API.get() else {
            return;
        };
        let pending = self.pending.into_iter().flat_map(|call| {
            [Some(call.function), Some(call.args), call.kwargs]
                .into_iter()
                .flatten()
        });
        for kept in self
            .outcomes
            .into_values()
            .map(|(_, value)| value)
            .chain(pending)
        {
            unsafe { (api.decref)(kept.0) };
        }
    }
}

impl Python {
    fn keep(&self, value: Raw) -> Kept {
        unsafe { (self.0.incref)(value) };
        Kept(value)
    }

    /// Borrow a kept reference as a new owned object.
    fn held(&self, kept: &Kept) -> Result<Object<'_>> {
        unsafe { (self.0.incref)(kept.0) };
        self.object(kept.0, "recorded call")
    }

    /// Call with received arguments; `None` leaves the raised exception set.
    pub(super) fn call_raw<'py>(
        &'py self,
        function: &Object<'py>,
        args: &Object<'py>,
        kwargs: Option<&Object<'py>>,
    ) -> Option<Result<Object<'py>>> {
        let kwargs = kwargs.map_or(std::ptr::null_mut(), |kwargs| kwargs.value);
        let value = unsafe { (self.0.call)(function.value, args.value, kwargs) };
        (!value.is_null()).then(|| self.object(value, "keeper call"))
    }

    /// Run a call now and record its value or exception under `key`.
    fn record<'py>(
        &'py self,
        id: i64,
        key: String,
        function: &Object<'py>,
        args: &Object<'py>,
        kwargs: Option<&Object<'py>>,
    ) -> Result<()> {
        let outcome = match self.call_raw(function, args, kwargs) {
            Some(value) => (false, value?),
            None => {
                let (mut kind, mut error, mut trace) = (
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
                unsafe {
                    (self.0.fetch_error)(&mut kind, &mut error, &mut trace);
                    (self.0.normalize_error)(&mut kind, &mut error, &mut trace);
                    for object in [kind, trace] {
                        if !object.is_null() {
                            (self.0.decref)(object);
                        }
                    }
                }
                (true, self.object(error, "recorded exception")?)
            }
        };
        let kept = (outcome.0, self.keep(outcome.1.value));
        super::REQUESTS.with(id, |request| request.outcomes.insert(key, kept));
        Ok(())
    }

    /// Hand a recorded outcome to the caller as the call itself would have.
    fn replay(&self, id: i64, key: &str) -> Result<Option<Option<Object<'_>>>> {
        let found = super::REQUESTS
            .with(id, |request| {
                request
                    .outcomes
                    .get(key)
                    .map(|(raised, kept)| (*raised, kept.0))
            })
            .flatten();
        let Some((raised, value)) = found else {
            return Ok(None);
        };
        let value = self.held(&Kept(value))?;
        if !raised {
            return Ok(Some(Some(value)));
        }
        let kind = self.module("builtins")?.method("type", &[&value])?;
        unsafe { (self.0.set_exception)(kind.value, value.value) };
        Ok(Some(None))
    }
}

impl Pending {
    /// Run the call that was refused under the lock and record it for the next attempt.
    pub(super) fn perform(&self, py: &Python, id: i64, variable: &Object<'_>) -> Result<()> {
        let function = py.held(&self.function)?;
        let args = py.held(&self.args)?;
        let kwargs = self.kwargs.as_ref().map(|kept| py.held(kept)).transpose()?;
        // A negative id marks the inside of a read: its own processes are not recorded.
        let token = self
            .read
            .then(|| variable.method("set", &[&py.int(-id)?]))
            .transpose()?;
        let done = py.record(id, self.key.clone(), &function, &args, kwargs.as_ref());
        if let Some(token) = token {
            variable.method("reset", &[&token])?;
        }
        done
    }
}

/// Replay, run unlocked, or unwind the verb because the lock is held.
#[allow(clippy::too_many_arguments)]
fn answer<'py>(
    py: &'py Python,
    shared: &Object<'py>,
    id: i64,
    key: String,
    read: bool,
    function: &Object<'py>,
    args: &Object<'py>,
    kwargs: Option<&Object<'py>>,
    what: &str,
) -> Result<Option<Object<'py>>> {
    let (variable, miss) = (shared.tuple_at(0)?, shared.tuple_at(1)?);
    let request = id.abs();
    if let Some(recorded) = py.replay(request, &key)? {
        return Ok(recorded);
    }
    if id > 0 && py.holds()? {
        let late = super::REQUESTS
            .with(request, |state| state.committed || state.forced)
            .unwrap_or(true);
        if !late {
            let pending = Pending {
                key,
                read,
                function: py.keep(function.value),
                args: py.keep(args.value),
                kwargs: kwargs.map(|kwargs| py.keep(kwargs.value)),
            };
            super::REQUESTS.with(request, |state| state.pending = Some(pending));
            let message = py.text(what)?;
            unsafe { (py.0.set_exception)(miss.value, message.value) };
            return Ok(None);
        }
        eprintln!("keeper: call_under_request_lock kind={what}");
    }
    let token = (read && id > 0)
        .then(|| variable.method("set", &[&py.int(-request)?]))
        .transpose()?;
    let done = py.record(request, key.clone(), function, args, kwargs);
    if let Some(token) = token {
        variable.method("reset", &[&token])?;
    }
    done?;
    Ok(py.replay(request, &key)?.flatten())
}

/// Borrow the keyword dictionary of a callback, if it got one.
fn borrowed<'py>(py: &'py Python, kwargs: Raw) -> Result<Option<Object<'py>>> {
    (!kwargs.is_null())
        .then(|| py.held(&Kept(kwargs)))
        .transpose()
}

/// How often this attempt has now made the call `shape`.
fn occurrence(id: i64, shape: &str) -> usize {
    super::REQUESTS
        .with(id, |state| {
            let count = state.ran.entry(shape.to_owned()).or_default();
            *count += 1;
            *count
        })
        .unwrap_or(0)
}

/// `subprocess.run`, the one place the Keeper starts its git, gh and helper processes.
pub(super) unsafe extern "C" fn run(data: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let function = data.tuple_at(1)?;
        let kwargs = borrowed(py, kwargs)?;
        let Some(id) = py.request_id(&shared.tuple_at(0)?)? else {
            return py.call_raw(&function, &args, kwargs.as_ref()).transpose();
        };
        let command: Value = args
            .tuple_at(0)
            .ok()
            .and_then(|command| command.decode_json().ok())
            .unwrap_or(Value::Null);
        let key = match main_fetch(&command) {
            Some(repository) => format!("fetch {repository}"),
            // Inside a recorded read the other processes belong to that read.
            None if id < 0 => return py.call_raw(&function, &args, kwargs.as_ref()).transpose(),
            None => {
                let shape = process_key(py, &args, kwargs.as_ref())?;
                format!("{} {shape}", occurrence(id, &shape))
            }
        };
        answer(
            py,
            &shared,
            id,
            key,
            false,
            &function,
            &args,
            kwargs.as_ref(),
            "process",
        )
    })
}

/// The decisions document and the two HTTP evidence clients: one read per request each.
pub(super) unsafe extern "C" fn read(data: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let function = data.tuple_at(1)?;
        let label = py.decode(&data.tuple_at(2)?)?;
        let kwargs = borrowed(py, kwargs)?;
        let id = py.request_id(&shared.tuple_at(0)?)?;
        let Some(id) = id.filter(|id| *id > 0) else {
            return py.call_raw(&function, &args, kwargs.as_ref()).transpose();
        };
        // The document path, the status URL, the task and project, or method, URL and body.
        let target = match label.as_str() {
            "decisions" => vec![args.tuple_at(0)?],
            "forgejo" => vec![args.tuple_at(1)?],
            "semaphore" => vec![args.tuple_at(1)?, args.tuple_at(2)?],
            _ => vec![args.tuple_at(0)?, args.tuple_at(1)?, args.tuple_at(3)?],
        };
        let repr = py.module("builtins")?.attr("repr")?;
        let mut key = label.clone();
        for part in target {
            key.push(' ');
            key.push_str(&py.decode(&repr.call(&[&part], &[])?)?);
        }
        // A GitHub request may change something: it replays in order, like a process.
        if label == "github" {
            key = format!("{} {key}", occurrence(id, &key));
        }
        answer(
            py,
            &shared,
            id,
            key,
            true,
            &function,
            &args,
            kwargs.as_ref(),
            &label,
        )
    })
}
