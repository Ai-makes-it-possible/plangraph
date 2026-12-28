//! Give diagnostic GETs a pinned decision log with a bounded age.
mod context;
#[cfg(test)]
#[path = "read_tests.rs"]
mod read_tests;

use super::{head, ledger, wrap, Object, Python, Raw, Result};
use crate::keeper_policy::refresh_preview::python::{
    batch::{invoke, method},
    Api, MethodDef,
};
use pyo3::prelude::*;
use std::{
    cell::RefCell,
    ffi::CStr,
    marker::PhantomData,
    ptr,
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

const CACHE: &str = "_native_decisions_read_cache";
const STATE: &CStr = c"keeper.decisions-read-cache";
const INSTALLED: &str = "_native_get_context_bound";
const REFRESH_INTERVAL: Duration = Duration::from_secs(15);
const MAX_AGE: Duration = Duration::from_secs(60);
const BACKGROUND_LIMIT: Duration = Duration::from_secs(20);

static HANDLE: MethodDef = method(c"native_decision_get", handle);
static HEADERS: MethodDef = method(c"native_decision_headers", headers);
static DOCUMENT: MethodDef = head::keywords(c"native_cached_decision_document", document);

struct Commit {
    sha: String,
    text: String,
}

#[derive(Clone, Default)]
struct View {
    commit: Option<Arc<Commit>>,
    last_success: Option<Instant>,
    failed: Option<&'static str>,
    refreshing: bool,
    current: bool,
}

impl View {
    /// Measure from the successful origin look that supplied the document.
    fn age(&self, now: Instant) -> Option<Duration> {
        self.last_success
            .map(|seen| now.saturating_duration_since(seen))
    }

    /// Report freshness of the pinned commit using the time the response is sent.
    fn status(&self, now: Instant) -> String {
        let age = self.age(now);
        let mut status = match (self.current, self.commit.as_ref(), age) {
            (true, _, _) => "current".into(),
            (false, Some(_), Some(age)) => format!("checked {} seconds ago", age.as_secs()),
            _ => "unavailable".into(),
        };
        if self.refreshing {
            status.push_str("; refreshing");
        }
        if let Some(reason) = self.failed {
            status.push_str(&format!("; refresh failed: {reason}"));
        }
        let sha = self
            .commit
            .as_ref()
            .map_or("unknown", |commit| commit.sha.as_str());
        let age = age.map_or_else(|| "unknown".into(), |age| age.as_secs().to_string());
        format!("{status}; commit={sha}; origin_age_seconds={age}")
    }
}

#[derive(Default)]
struct State {
    view: View,
    next_attempt: Option<Instant>,
    inflight: Option<Arc<Look>>,
}

#[derive(Default)]
struct Look {
    result: Mutex<Option<View>>,
    finished: Condvar,
}

impl Look {
    /// Wait for this attempt, even if another attempt starts before the waiter wakes.
    fn wait(&self, deadline: Instant, last_success: Option<Instant>) -> View {
        let timeout = deadline.saturating_duration_since(Instant::now());
        let (result, _) = self
            .finished
            .wait_timeout_while(self.result.lock().unwrap(), timeout, |result| {
                result.is_none()
            })
            .unwrap();
        result.clone().unwrap_or_else(|| View {
            last_success,
            failed: Some(head::UNREAD),
            ..View::default()
        })
    }
}

#[derive(Default)]
struct Request {
    decisions: Option<View>,
    work_index_pending: bool,
}

thread_local! {
    static REQUEST: RefCell<Option<Request>> = const { RefCell::new(None) };
}

pub(in super::super) fn install(py: &Python) -> Result<()> {
    let handler = py.module("plangraph.keeper.api")?.attr("KeeperHandler")?;
    if handler.attr_or_none(INSTALLED)?.truth()? {
        return Ok(());
    }
    let adapter = py
        .module("plangraph.keeper.evidence_decisions")?
        .attr("DecisionsAdapter")?;
    wrap(py, &adapter, "_read_document", &DOCUMENT)?;
    wrap(py, &handler, "_handle", &HANDLE)?;
    wrap(py, &handler, "end_headers", &HEADERS)?;
    context::install(py)?;
    handler.set(INSTALLED, &py.module("builtins")?.attr("True")?)
}

unsafe extern "C" fn handle(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if py.decode(&args.tuple_at(1)?)? != "GET" {
            return original.forward_keywords(&args, ptr::null_mut());
        }
        let path = args.tuple_at(0)?.attr("path")?;
        let parsed = py.module("urllib.parse")?.method("urlsplit", &[&path])?;
        let path = py.decode(&parsed.attr("path")?)?;
        let verb = path
            .strip_prefix("/v1/")
            .and_then(|path| path.split('/').find(|part| !part.is_empty()));
        if !matches!(verb, Some("ready" | "show")) {
            return original.forward_keywords(&args, ptr::null_mut());
        }
        REQUEST.set(Some(Request::default()));
        let reply = original.forward_keywords(&args, ptr::null_mut());
        REQUEST.set(None);
        reply
    })
}

/// Add diagnostics for the same decision document the request used.
unsafe extern "C" fn headers(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let (decisions, work_index_pending) = REQUEST
            .with_borrow(|request| {
                request
                    .as_ref()
                    .map(|request| (request.decisions.clone(), request.work_index_pending))
            })
            .unwrap_or_default();
        let handler = args.tuple_at(0)?;
        let send = |name: &str, value: &str| {
            handler.method("send_header", &[&py.text(name)?, &py.text(value)?])
        };
        if let Some(view) = decisions {
            if let Some(commit) = &view.commit {
                send("Keeper-Decisions-Commit", &commit.sha)?;
            }
            send("Keeper-Decisions-Status", &view.status(Instant::now()))?;
        }
        if work_index_pending {
            send("Keeper-Work-Index", "unavailable; first refresh pending")?;
        }
        original.forward_keywords(&args, ptr::null_mut())
    })
}

unsafe extern "C" fn document(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let adapter = args.tuple_at(0)?;
        if !REQUEST.with_borrow(Option::is_some)
            || !adapter.attr("_from_origin")?.truth()?
            || !adapter.attr("_path")?.truth()?
            || ledger::config(&adapter)?.is_some()
        {
            return original.forward_keywords(&args, kwargs);
        }
        let pinned = REQUEST.with_borrow(|request| {
            request
                .as_ref()
                .and_then(|request| request.decisions.clone())
        });
        let view = match pinned {
            Some(view) => view,
            None => {
                let view = cached(&adapter)?;
                REQUEST.with_borrow_mut(|request| {
                    request.as_mut().unwrap().decisions = Some(view.clone());
                });
                view
            }
        };
        match view.commit {
            Some(commit) => py.text(&commit.text).map(Some),
            None => head::unreadable(py, view.failed.unwrap_or(head::FETCH_FAILED)),
        }
    })
}

/// One adapter is shared by the writer and its shallow committed-read views.
fn cached(adapter: &Object<'_>) -> Result<View> {
    let capsule = storage(adapter, CACHE, STATE, || {
        Ok(Arc::new(Mutex::new(State::default())))
    })?;
    // This capsule name is used only for Arc<Mutex<State>>.
    let state = unsafe { state_at::<Arc<Mutex<State>>>(&capsule, STATE)? };
    {
        let shared = state.lock().unwrap();
        if shared
            .view
            .age(Instant::now())
            .is_some_and(|age| age < REFRESH_INTERVAL)
        {
            return Ok(shared.view.clone());
        }
    }
    // Calculate the fresh reader's budget on the request thread, where its deadline lives.
    let now = Instant::now();
    let seconds = head::read_budget(adapter.python, adapter)?.decode_json::<f64>()?;
    let deadline = Duration::try_from_secs_f64(seconds)
        .ok()
        .and_then(|limit| now.checked_add(limit))
        .ok_or("invalid Keeper decision read budget")?;
    let mut shared = state.lock().unwrap();
    let now = Instant::now();
    let must_wait = shared.view.age(now).is_none_or(|age| age >= MAX_AGE);
    if shared.inflight.is_none()
        && (must_wait || shared.next_attempt.is_none_or(|next| now >= next))
    {
        let refresh_deadline = if must_wait {
            deadline
        } else {
            deadline.min(now + BACKGROUND_LIMIT)
        };
        start(state, &mut shared, adapter, refresh_deadline);
    }
    if must_wait {
        if let Some(look) = shared.inflight.clone() {
            let last_success = shared.view.last_success;
            drop(shared);
            return Ok(pyo3::Python::attach(|py| {
                py.detach(|| look.wait(deadline, last_success))
            }));
        }
    }
    let mut view = shared.view.clone();
    view.refreshing = shared.inflight.is_some();
    if must_wait {
        view.commit = None;
    }
    Ok(view)
}

/// Run one origin look for the adapter and publish its result to all waiting requests.
fn start(state: &Arc<Mutex<State>>, shared: &mut State, adapter: &Object<'_>, deadline: Instant) {
    let state = Arc::clone(state);
    let adapter = pyo3::Python::attach(|py| adapter.to_bound(py).unbind());
    let look = Arc::new(Look::default());
    shared.inflight = Some(Arc::clone(&look));
    if thread::Builder::new()
        .name("keeper-decision-refresh".into())
        .spawn(move || {
            let refreshed = refresh(adapter, deadline);
            let mut state = state.lock().unwrap();
            finish(&mut state, refreshed);
            let mut view = state.view.clone();
            view.current = view.failed.is_none();
            if !view.current {
                view.commit = None;
            }
            *look.result.lock().unwrap() = Some(view);
            look.finished.notify_all();
        })
        .is_err()
    {
        finish(shared, Err(head::FETCH_FAILED));
    }
}

/// Publish the latest attempt while preserving the last successful look for bounded reuse.
fn finish(state: &mut State, refreshed: std::result::Result<Commit, &'static str>) {
    let now = Instant::now();
    match refreshed {
        Ok(commit) => {
            state.view.commit = Some(Arc::new(commit));
            state.view.last_success = Some(now);
            state.view.failed = None;
        }
        Err(reason) => state.view.failed = Some(reason),
    }
    state.inflight = None;
    state.next_attempt = Some(now + REFRESH_INTERVAL);
}

/// Reuse the fresh reader's isolated credentials, exact fetch result and pinned blob.
fn refresh(adapter: Py<PyAny>, deadline: Instant) -> std::result::Result<Commit, &'static str> {
    pyo3::Python::attach(|attached| {
        let py = Python(Api::load(libc::RTLD_DEFAULT)?, PhantomData);
        let adapter = py.object(
            adapter.into_bound(attached).into_ptr().cast(),
            "refresh decisions",
        )?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(Err(head::UNREAD));
        }
        let limit = py.json(&remaining.as_secs_f64())?;
        head::within(&py, &limit, |_| match head::read_origin(&py, &adapter)? {
            Ok(doc) => Ok(Ok(Commit {
                sha: doc.head,
                text: py.decode(&doc.text)?,
            })),
            Err(reason) => Ok(Err(reason)),
        })
    })
    .unwrap_or(Err(head::UNREAD))
}

/// Tie a worker's Rust state to its Python adapter's lifetime.
fn storage<'py, T: Send + 'static>(
    owner: &Object<'py>,
    attr: &str,
    name: &'static CStr,
    init: impl FnOnce() -> Result<T>,
) -> Result<Object<'py>> {
    let existing = owner.attr_or_none(attr)?;
    let py = owner.python;
    if existing.value != py.module("builtins")?.attr("None")?.value {
        return Ok(existing);
    }
    let value = init()?;
    let capsule = pyo3::Python::attach(|attached| {
        pyo3::types::PyCapsule::new(attached, value, Some(name.to_owned()))
            .map(|capsule| capsule.into_ptr().cast())
            .map_err(|_| "cannot allocate Keeper refresh state")
    })?;
    let capsule = py.object(capsule, "Keeper refresh state")?;
    owner.set(attr, &capsule)?;
    Ok(capsule)
}

/// The caller must supply the type originally stored under this unique capsule name.
unsafe fn state_at<'a, T>(capsule: &'a Object<'_>, name: &CStr) -> Result<&'a T> {
    let raw = unsafe { (capsule.python.0.capsule_pointer)(capsule.value, name.as_ptr()) };
    unsafe { raw.cast::<T>().as_ref() }
        .ok_or_else(|| capsule.python.error("read Keeper refresh state"))
}

#[cfg(test)]
#[test]
/// A failed look preserves the last successful commit and its observed time.
fn failed_decision_refresh_preserves_the_last_success() {
    let mut state = State::default();
    finish(&mut state, Err(head::FETCH_FAILED));
    assert!(state.view.commit.is_none());
    assert!(state.view.last_success.is_none());
    assert_eq!(state.view.failed, Some(head::FETCH_FAILED));

    finish(
        &mut state,
        Ok(Commit {
            sha: "first".into(),
            text: "first document".into(),
        }),
    );
    let first = Arc::clone(state.view.commit.as_ref().unwrap());
    let first_success = state.view.last_success.unwrap();
    state.inflight = Some(Arc::new(Look::default()));
    finish(&mut state, Err(head::FETCH_FAILED));
    assert!(Arc::ptr_eq(&first, state.view.commit.as_ref().unwrap()));
    assert_eq!(state.view.last_success, Some(first_success));
    assert_eq!(state.view.failed, Some(head::FETCH_FAILED));
    assert!(state.inflight.is_none());

    finish(
        &mut state,
        Ok(Commit {
            sha: "second".into(),
            text: "second document".into(),
        }),
    );
    assert_eq!(state.view.commit.as_ref().unwrap().sha, "second");
    assert_eq!(state.view.failed, None);
}
