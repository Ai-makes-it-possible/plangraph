//! One read of the decisions per request, taken before the request lock.
mod head;

use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use serde_json::Value;
use std::{cell::RefCell, ptr};

static HANDLE: MethodDef = method(c"native_decision_request", handle);
static BODY: MethodDef = method(c"native_decision_body", body);
static WRITE: MethodDef = method(c"native_decision_write", write);

/// Where the handler keeps its open snapshot of the decisions.
const SNAPSHOT: &str = "_native_decision_snapshot";

/// What the request on this thread knows about the decisions it has read.
#[derive(Default)]
struct Scope {
    adapter: usize,
    /// The commit of origin/main whose document this request used.
    head: Option<String>,
    /// The class of the strict read that just failed, for the lenient read behind it.
    failed: Option<&'static str>,
    armed: bool,
    committed: bool,
    moved: bool,
    moves: u8,
}

thread_local! {
    static SCOPE: RefCell<Option<Scope>> = const { RefCell::new(None) };
}

/// Use the scope of this thread's request, if it has one.
fn scoped<T>(work: impl FnOnce(&mut Scope) -> T) -> Option<T> {
    SCOPE.with(|scope| scope.borrow_mut().as_mut().map(work))
}

/// Whether a request shares one document, and if so whether it reads it before the lock.
fn wanted(verb: &str, body: &Value) -> Option<bool> {
    let named = |field: &str| body[field].as_str().is_some_and(|text| !text.is_empty());
    let decision = |op: &Value| {
        op["op"] == "close_on_decision" || (op["op"] == "add_evidence" && op["kind"] == "decision")
    };
    match verb {
        "apply_ops" => Some(
            body["ops"]
                .as_array()
                .is_some_and(|ops| ops.iter().any(decision)),
        ),
        "add_evidence" | "add_evidence_router" => Some(body["kind"] == "decision"),
        // The other route reads its own row and does not use the shared document.
        "close_on_decision" => body["decision_ref"].is_null().then(|| named("batch_ref")),
        "close_merged" => Some(named("decision_id") || !body["waive_seats"].is_null()),
        "reopen" | "answer" | "withdraw_review" | "waive_second_family" => {
            Some(named("decision_id"))
        }
        "submit" => Some(false),
        _ => None,
    }
}

/// Wrap the request handler's steps; the Keeper's own code stays as it is.
pub(super) fn install(py: &Python) -> Result<()> {
    let handler = py.module("plangraph.keeper.api")?.attr("KeeperHandler")?;
    wrap(py, &handler, "_handle", &HANDLE)?;
    wrap(py, &handler, "_read_body", &BODY)?;
    wrap(py, &handler, "_write", &WRITE)?;
    head::install(py)
}

/// Replace a method by a native one which receives the original as its payload.
fn wrap(py: &Python, class: &Object<'_>, name: &str, native: &'static MethodDef) -> Result<()> {
    let wrapped = py.scoped_callable(native, &class.attr(name)?)?;
    let descriptor = py.object(
        unsafe { (py.0.instance_method)(wrapped.value) },
        "decision read method",
    )?;
    class.set(name, &descriptor)
}

/// Leave the request's snapshot on every way out of the request.
unsafe extern "C" fn handle(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        SCOPE.set(None);
        let reply = original.forward_keywords(&args, ptr::null_mut())?;
        if SCOPE.take().is_none() {
            return Ok(reply);
        }
        let handler = args.tuple_at(0)?;
        let Some(reply) = reply else {
            return py.preserve_error(|| leave(py, &handler));
        };
        leave(py, &handler)?;
        Ok(Some(reply))
    })
}

/// Read the document after the body has arrived and before the lock is asked for.
unsafe extern "C" fn body(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(body) = original.forward_keywords(&args, ptr::null_mut())? else {
            return Ok(None);
        };
        // A body the hook cannot judge is served as before.
        if let Err(error) = begin(py, &args.tuple_at(0)?, &body) {
            eprintln!("keeper: decisions not read ahead: {error}");
        }
        Ok(Some(body))
    })
}

/// Open the snapshot for a verb that can read the decisions.
fn begin(py: &Python, handler: &Object<'_>, body: &Object<'_>) -> Result<()> {
    let path = py.decode(&handler.attr("path")?)?;
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let verb = path
        .strip_prefix("/v1/")
        .and_then(|rest| rest.split('/').find(|part| !part.is_empty()));
    let Some(verb) = verb else {
        return Ok(());
    };
    let Some(early) = wanted(verb, &body.decode_json()?) else {
        return Ok(());
    };
    let adapter = adapter(py, handler)?;
    let from_origin = adapter.attr_or_none("_from_origin")?.truth()?;
    if !from_origin || !adapter.attr_or_none("_path")?.truth()? {
        return Ok(());
    }
    enter(handler, &adapter)?;
    SCOPE.set(Some(Scope {
        adapter: adapter.value as usize,
        ..Scope::default()
    }));
    if early {
        read(py, &adapter)?;
    }
    Ok(())
}

/// The adapter every verb of this server reads the decisions through.
fn adapter<'py>(py: &'py Python, handler: &Object<'py>) -> Result<Object<'py>> {
    let store = handler.attr("server")?.attr("store")?;
    store.method("_adapter", &[&py.text("decisions")?])
}

/// Enter the adapter's snapshot for this thread and remember it on the handler.
fn enter(handler: &Object<'_>, adapter: &Object<'_>) -> Result<()> {
    let manager = adapter.method("snapshot", &[])?;
    manager.method("__enter__", &[])?;
    handler.set(SNAPSHOT, &manager)
}

/// Close the snapshot this handler opened.
fn leave(py: &Python, handler: &Object<'_>) -> Result<()> {
    let none = py.module("builtins")?.attr("None")?;
    handler
        .attr(SNAPSHOT)?
        .method("__exit__", &[&none, &none, &none])?;
    handler.delete(SNAPSHOT)
}

/// Read strictly into the snapshot. A failure is not kept: the verb asks again when it needs it.
fn read(py: &Python, adapter: &Object<'_>) -> Result<()> {
    let rows = adapter.attr("_rows_strict")?;
    if rows.call_preserving_error(&[], || Ok(()))?.is_none() {
        py.clear_exception();
    }
    Ok(())
}

/// Run the verb; when the decisions moved before its commit, read again and run it again.
unsafe extern "C" fn write(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| loop {
        let armed = scoped(|scope| {
            (scope.armed, scope.committed, scope.moved) = (true, false, false);
        });
        let reply = original.forward_keywords(&args, ptr::null_mut())?;
        let moved = armed.and_then(|()| {
            scoped(|scope| {
                scope.armed = false;
                scope.moved
            })
        });
        if moved != Some(true) {
            return Ok(reply);
        }
        // The attempt was rolled back by the Keeper's own handlers.
        if reply.is_none() {
            py.clear_exception();
        }
        again(py, &args.tuple_at(0)?)?;
    })
}

/// Outside the lock, replace the snapshot by one of the new document.
fn again(py: &Python, handler: &Object<'_>) -> Result<()> {
    let lock = handler.attr("server")?.attr("lock")?;
    let timing = py.module("plangraph.keeper.timing")?;
    let outside = timing.method("outside_request_lock", &[&lock])?;
    py.with(&outside, |_| {
        leave(py, handler)?;
        let adapter = adapter(py, handler)?;
        enter(handler, &adapter)?;
        scoped(|scope| (scope.head, scope.failed) = (None, None));
        read(py, &adapter)
    })
}
