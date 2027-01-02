//! One read of the decisions per request, taken before the request lock.
pub(in crate::keeper_policy::refresh_preview) mod head;
mod ledger;
#[cfg(test)]
mod tests;

use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use std::{
    cell::{Cell, RefCell},
    ptr,
};

static HANDLE: MethodDef = method(c"native_decision_request", handle);
static LABEL: MethodDef = method(c"native_decision_label", label);
static WRITE: MethodDef = method(c"native_decision_write", write);

/// Where the handler keeps its open snapshot of the decisions.
const SNAPSHOT: &str = "_native_decision_snapshot";

/// The verbs whose whole request shares one document.
const SHARED: [&str; 11] = [
    "apply_ops",
    "add_evidence",
    "add_evidence_router",
    "close_on_decision",
    "close_merged",
    "reopen",
    "reconfirm",
    "answer",
    "withdraw_review",
    "waive_second_family",
    "submit",
];

/// What the request on this thread knows about the decisions it has read.
#[derive(Default)]
struct Scope {
    adapter: usize,
    /// The sole decision this verb verifies in its pinned document.
    decision: Option<String>,
    /// These verbs also discover evidence IDs while reading their pinned document.
    check_rows: bool,
    /// The commit of origin/main whose document this request read.
    head: Option<String>,
    /// The class of the strict read that just failed, for the lenient read behind it.
    failed: Option<&'static str>,
    armed: bool,
    /// The running attempt has taken the document.
    used: bool,
    committed: bool,
    moved: bool,
    moves: u8,
}

thread_local! {
    static SCOPE: RefCell<Option<Scope>> = const { RefCell::new(None) };
    /// The handler of the request this thread serves, borrowed while `_handle` runs.
    static HANDLER: Cell<usize> = const { Cell::new(0) };
}

/// Use the scope of this thread's request, if it has one.
fn scoped<T>(work: impl FnOnce(&mut Scope) -> T) -> Option<T> {
    SCOPE.with(|scope| scope.borrow_mut().as_mut().map(work))
}

/// Wrap the request's steps; the Keeper's own code stays as it is.
pub(in crate::keeper_policy::refresh_preview) fn install(
    py: &Python,
    config: &Object<'_>,
) -> Result<()> {
    ledger::install(py, config)?;
    super::oversight::bind(py, config)?;
    let handler = py.module("plangraph.keeper.api")?.attr("KeeperHandler")?;
    wrap(py, &handler, "_handle", &HANDLE)?;
    wrap(py, &handler, "_write", &WRITE)?;
    // The dispatcher asks for this label with the verb and body it parsed, before the lock.
    let routes = py.module("plangraph.keeper.api_routes")?;
    let labelled = py.scoped_callable(&LABEL, &routes.attr("dispatch_label")?)?;
    routes.set("dispatch_label", &labelled)?;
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
        let handler = args.tuple_at(0)?;
        SCOPE.set(None);
        HANDLER.set(handler.value as usize);
        let reply = original.forward_keywords(&args, ptr::null_mut())?;
        HANDLER.set(0);
        if SCOPE.take().is_none() {
            return Ok(reply);
        }
        let Some(reply) = reply else {
            return py.preserve_error(|| leave(py, &handler));
        };
        leave(py, &handler)?;
        Ok(Some(reply))
    })
}

/// Read the document after the body has arrived and before the lock is asked for.
unsafe extern "C" fn label(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(label) = original.forward_keywords(&args, ptr::null_mut())? else {
            return Ok(None);
        };
        let address = HANDLER.get();
        if address != 0 {
            // The running `_handle` holds its handler.
            unsafe { (py.0.incref)(address as Raw) };
            let handler = py.object(address as Raw, "request handler")?;
            // An error here fails the request: it is never served without its check.
            begin(py, &handler, &args.tuple_at(0)?, &args.tuple_at(1)?)?;
        }
        Ok(Some(label))
    })
}

/// Open the snapshot for a verb that can read the decisions.
fn begin(py: &Python, handler: &Object<'_>, verb: &Object<'_>, body: &Object<'_>) -> Result<()> {
    let verb = py.decode(verb)?;
    if !SHARED.contains(&verb.as_str()) {
        return Ok(());
    }
    let adapter = adapter(py, handler)?;
    let from_origin = adapter.attr_or_none("_from_origin")?.truth()?;
    if ledger::config(&adapter)?.is_none()
        && (!from_origin || !adapter.attr_or_none("_path")?.truth()?)
    {
        return Ok(());
    }
    let decision = named_decision(py, &verb, body)?;
    enter(handler, &adapter)?;
    SCOPE.set(Some(Scope {
        adapter: adapter.value as usize,
        decision,
        check_rows: matches!(
            verb.as_str(),
            "apply_ops" | "close_merged" | "close_on_decision"
        ),
        ..Scope::default()
    }));
    // A body that cannot be judged is not read ahead; the verb's own read is checked all the same.
    match names_a_decision(py, &verb, body) {
        Ok(true) => read(py, &adapter),
        Ok(false) => Ok(()),
        Err(error) => {
            eprintln!("keeper: decisions not read ahead: {error}");
            Ok(())
        }
    }
}

/// Name the decision only when the verb uses no other decision as authority.
fn named_decision(py: &Python, verb: &str, body: &Object<'_>) -> Result<Option<String>> {
    let id = match verb {
        "reconfirm" => {
            let decision = field(py, body, "decision")?;
            if !is_a(py, &decision, "str")? {
                return Ok(None);
            }
            let pattern = py
                .module("plangraph.keeper.context_sources")?
                .attr("_DID_RE")?;
            let found = pattern.method("fullmatch", &[&decision.method("strip", &[])?])?;
            if !found.truth()? {
                return Ok(None);
            }
            let digits = found.method("group", &[&py.int(1)?])?;
            let number = py.module("builtins")?.method("int", &[&digits])?;
            return Ok(Some(format!("D-{}", number.decode_json::<u64>()?)));
        }
        "answer" | "reopen" | "withdraw_review" | "waive_second_family" => {
            field(py, body, "decision_id")?
        }
        "close_merged" => {
            let id = field(py, body, "decision_id")?;
            let seat = field(py, body, "waive_seats")?;
            if !is_a(py, &id, "str")? {
                return Ok(None);
            }
            if seat.truth()? && !says(py, &seat, &py.decode(&id)?)? {
                return Ok(None);
            }
            id
        }
        "add_evidence" | "add_evidence_router"
            if says(py, &field(py, body, "kind")?, "decision")? =>
        {
            field(py, &field(py, body, "ref")?, "id")?
        }
        _ => return Ok(None),
    };
    if !is_a(py, &id, "str")? {
        return Ok(None);
    }
    Ok(Some(py.decode(&id)?).filter(|id| pg_worker_core::review_run::valid_decision(id)))
}

/// Whether the parsed body asks for something that needs the document.
fn names_a_decision(py: &Python, verb: &str, body: &Object<'_>) -> Result<bool> {
    let none = py.module("builtins")?.attr("None")?;
    let named = |name: &str| -> Result<bool> {
        let value = field(py, body, name)?;
        Ok(is_a(py, &value, "str")? && value.truth()?)
    };
    match verb {
        "apply_ops" => {
            let ops = field(py, body, "ops")?;
            if !is_a(py, &ops, "list")? {
                return Ok(false);
            }
            let builtins = py.module("builtins")?;
            let end = builtins.method("object", &[])?;
            let each = builtins.method("iter", &[&ops])?;
            loop {
                let op = builtins.method("next", &[&each, &end])?;
                if op.value == end.value {
                    return Ok(false);
                }
                let kind = field(py, &op, "op")?;
                if says(py, &kind, "close_on_decision")?
                    || (says(py, &kind, "add_evidence")?
                        && says(py, &field(py, &op, "kind")?, "decision")?)
                {
                    return Ok(true);
                }
            }
        }
        "add_evidence" | "add_evidence_router" => says(py, &field(py, body, "kind")?, "decision"),
        // The other route reads its own row and does not use the shared document.
        "close_on_decision" => {
            Ok(field(py, body, "decision_ref")?.value == none.value && named("batch_ref")?)
        }
        "close_merged" => {
            Ok(named("decision_id")? || field(py, body, "waive_seats")?.value != none.value)
        }
        "reconfirm" => named("decision"),
        "reopen" | "answer" | "withdraw_review" | "waive_second_family" => named("decision_id"),
        _ => Ok(false),
    }
}

/// The field of a parsed JSON object; `None` when the value is no object.
fn field<'py>(py: &'py Python, value: &Object<'py>, name: &str) -> Result<Object<'py>> {
    if !is_a(py, value, "dict")? {
        return py.module("builtins")?.attr("None");
    }
    value.method("get", &[&py.text(name)?])
}

fn is_a(py: &Python, value: &Object<'_>, kind: &str) -> Result<bool> {
    let builtins = py.module("builtins")?;
    builtins
        .method("isinstance", &[value, &builtins.attr(kind)?])?
        .truth()
}

fn says(py: &Python, value: &Object<'_>, text: &str) -> Result<bool> {
    let operator = py.module("operator")?;
    operator.method("eq", &[value, &py.text(text)?])?.truth()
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

/// Retry a moved-head write only after its original writer survives the rollback.
unsafe extern "C" fn write(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if scoped(|_| ()).is_none() {
            return original.forward_keywords(&args, ptr::null_mut());
        }
        let handler = args.tuple_at(0)?;
        let store = handler.attr("server")?.attr("store")?;
        let writer = store.attr("conn")?;
        let signal = head::moved_signal(py)?;
        loop {
            scoped(|scope| {
                scope.armed = true;
                (scope.used, scope.committed, scope.moved) = (false, false, false);
            });
            let reply = original.forward_keywords(&args, ptr::null_mut())?;
            let moved = scoped(|scope| {
                scope.armed = false;
                scope.moved
            });
            // A rollback error wins over the signal that requested the rollback.
            if moved != Some(true) || reply.is_some() || !py.clear_if(&signal) {
                return Ok(reply);
            }
            if store.attr("conn")?.value != writer.value {
                let kind = py
                    .module("plangraph.keeper.errors")?
                    .attr("ConnectionLost")?;
                let error = kind.call(&[], &[])?;
                unsafe { (py.0.set_exception)(kind.value, error.value) };
                return Ok(None);
            }
            // A successful unwind can leave a disconnect pending until the next SQL statement.
            // Probe under the request lock so loss reaches the HTTP handler before another fetch.
            writer.raising("execute", &[&py.text("SELECT 1")?])?;
            again(py, &handler)?;
        }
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

/// Exercise the real commit fence with a stale stamp and a transaction-local append.
#[cfg(all(test, unix))]
pub(super) fn assert_keeper_commit_fence(py: &Python, conn: &Object<'_>) {
    use super::decision_rows::store;
    let signal = head::moved_signal(py).unwrap();
    let before = ledger::stamp(&store::head(py, conn).unwrap());
    conn.method("execute", &[&py.text("BEGIN IMMEDIATE").unwrap()])
        .unwrap();
    conn.method(
        "execute",
        &[&py
            .text(
                "INSERT INTO decision_rows(id,project,line,kind,recorded_by) VALUES
        (19999,'demo','fixture stale premise','decision','fixture-router')",
            )
            .unwrap()],
    )
    .unwrap();
    SCOPE.set(Some(Scope {
        armed: true,
        used: true,
        head: Some(before.clone()),
        ..Scope::default()
    }));
    let commit = conn
        .attr("execute")
        .unwrap()
        .call_preserving_error(&[&py.text("COMMIT").unwrap()], || Ok(()))
        .unwrap();
    assert!(commit.is_none(), "an outdated document committed");
    assert!(py.clear_if(&signal));
    assert_eq!(scoped(|scope| scope.moved), Some(true));
    SCOPE.set(None);
    conn.method("execute", &[&py.text("ROLLBACK").unwrap()])
        .unwrap();
    assert_eq!(ledger::stamp(&store::head(py, conn).unwrap()), before);
}

/// A COMMIT whose decision head query loses its session fails in the statement phase.
#[cfg(test)]
pub(super) fn assert_keeper_commit_session_loss(
    py: &Python,
    conn: &Object<'_>,
    terminate: impl FnOnce(i64),
) {
    use super::decision_rows::store;

    let before = ledger::stamp(&store::head(py, conn).unwrap());
    let pid = store::select(py, conn, "SELECT pg_backend_pid()::text", &[]).unwrap();
    conn.method("execute", &[&py.text("BEGIN IMMEDIATE").unwrap()])
        .unwrap();
    let execute = conn.attr("execute").unwrap();
    let commit = py.text("COMMIT").unwrap();
    SCOPE.set(Some(Scope {
        armed: true,
        used: true,
        head: Some(before),
        ..Scope::default()
    }));
    terminate(pid);
    let result = execute
        .call_preserving_error(&[&commit], || Ok(()))
        .unwrap();
    SCOPE.set(None);
    assert!(result.is_none(), "a lost session appeared to commit");
    let (kind, error, _) = py.take_exception().unwrap();
    assert_eq!(
        py.decode(&kind.attr("__name__").unwrap()).unwrap(),
        "ConnectionLost"
    );
    assert_eq!(
        py.decode(&error.attr("phase").unwrap()).unwrap(),
        "statement"
    );
}
