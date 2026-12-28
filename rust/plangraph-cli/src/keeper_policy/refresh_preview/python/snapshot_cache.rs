//! Install the native cache on Keeper's existing authenticated HTTP and writer paths.
mod bridge;
pub(in crate::keeper_policy) mod cache;
mod gzip;
mod projection;
mod publish;
pub(in crate::keeper_policy) mod reads;
mod timing;
use bridge::{forward, keyword, keywords, run_gate, wrap, Exception, SnapshotResult};
pub(in crate::keeper_policy) mod views;
mod writer;

use super::{
    batch::{invoke, method},
    deployment::{legacy_mark, revision, Revision},
    MethodDef, Object, Python, Raw, Result,
};
use cache::{Admission, Generation, Head, Required, HTTP_WAIT};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use writer::{committed, without_writer_lock, write};

static READ: MethodDef = keywords(c"native_snapshot_read", read);
static READ_STORE: MethodDef = keywords(c"native_snapshot_read_store", read_store);
static WRITE: MethodDef = method(c"native_snapshot_write", write);
static NOW: MethodDef = method(c"native_snapshot_authorized", authorized);
static RUN_GATE: MethodDef = method(c"native_snapshot_run_gate", run_gate);

impl Python {
    /// Install before daemon.run creates the server or starts background workers.
    pub(in crate::keeper_policy) fn bind_snapshot_cache(&self) -> Result<()> {
        let api = self.module("plangraph.keeper.api")?;
        let routes = self.module("plangraph.keeper.api_routes")?;
        routes.set(
            "run_gate",
            &self.scoped_callable(&RUN_GATE, &routes.attr("run_gate")?)?,
        )?;
        let handler = api.attr("KeeperHandler")?;
        wrap(self, &handler, "_read", &READ)?;
        wrap(
            self,
            &api.attr("KeeperHTTPServer")?,
            "read_store",
            &READ_STORE,
        )?;
        timing::install(self, &handler)?;
        reads::install(self)?;
        let writer = self.scoped_callable(&WRITE, &api.attr("write_snapshot")?)?;
        api.set("write_snapshot", &writer)?;
        self.module("plangraph.keeper.snapshot_writer")?
            .set("write_snapshot", &writer)
    }
}

/// Supply the authorized view's time to the canonical builder.
unsafe extern "C" fn authorized(none: Raw, args: Raw) -> Raw {
    invoke(none, args, |_, _, args| args.tuple_at(0).map(Some))
}

/// Run Store's existing policy, revalidation and audit before accessing the cache.
fn authorize<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let none = py.module("builtins")?.attr("None")?;
    let now = py.scoped_callable(&NOW, &none)?;
    store
        .attr("_run")?
        .call_preserving_error(&[principal, &py.text("snapshot")?, &none, &now], || Ok(()))
}

/// Retain the original committed context so the cache can close it before a native wait.
unsafe extern "C" fn read_store(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if !kwargs.is_null() {
            return Ok(forward(&original, &args, kwargs));
        }
        let Some(handler) = timing::snapshot_handler(py) else {
            return Ok(forward(&original, &args, kwargs));
        };
        let yes = py.module("builtins")?.attr("True")?;
        let manager = original.call(&[&args.tuple_at(0)?], &[("defer_audit", &yes)])?;
        handler.set("_native_snapshot_reader", &manager)?;
        Ok(Some(manager))
    })
}

/// Bind at the existing dispatch seam after the run gate has checked this request.
unsafe extern "C" fn read(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let handler = args.tuple_at(0)?;
        let server = handler.attr("server")?;
        let verb = py.decode(&args.tuple_at(1)?)?;
        if matches!(verb.as_str(), "ready" | "show") {
            return read_finished(py, &handler, &server, &original, &args, kwargs, &verb);
        }
        if verb != "snapshot" || !server.attr_or_none("read_path")?.truth()? {
            return Ok(forward(&original, &args, kwargs));
        }
        let principal = args.tuple_at(4)?;
        let store = keyword(py, kwargs, c"store");
        let auth_store = match &store {
            Some(store) => store.owned(),
            None => server.attr("store")?,
        };
        let Some(now) = authorize(py, &auth_store, &principal)? else {
            return Ok(None);
        };
        let Some(filters) = views::selectors(py, &args.tuple_at(3)?)? else {
            return Ok(None);
        };
        timing::view(filters.label());
        let gzip = gzip::requested(&handler)?;
        let mut costs = timing::Costs::new();
        costs.reader_start = timing::start().unwrap_or(costs.reader_start);
        let deadline = timing::deadline().unwrap_or_else(|| Instant::now() + HTTP_WAIT);
        let mut ask = Ask {
            deadline: Some(deadline),
            max_age: filters.max_age,
            required: timing::required(),
        };
        let result = if let Some(store) = store {
            let manager = handler.attr("_native_snapshot_reader")?;
            let generated = resolve(py, &server, &store, &now, &mut ask, &mut costs, || {
                Exception::call(&manager.attr("gen")?.attr("close")?, &[], &[]).map(drop)
            });
            generated.and_then(|resolution| {
                response(py, resolution, filters, gzip, &mut costs).map_err(Into::into)
            })
        } else {
            without_writer_lock(py, &server, || {
                Ok((|| {
                    let sampled = committed(py, &server, Some(&now), &mut ask, &mut costs);
                    let generated = match sampled {
                        Err(error) if error.report_reader_loss(&handler)? => {
                            Resolution::Unavailable
                        }
                        result => result?,
                    };
                    Ok(response(py, generated, filters, gzip, &mut costs)?)
                })())
            })?
        };
        timing::require(ask.required);
        timing::record(costs);
        match result {
            Ok(None) => refuse(py, "unavailable", "snapshot generation unavailable"),
            Ok(reply) => Ok(reply),
            Err(error) => error.raise(),
        }
    })
}

/// Convert a resolved artifact into the internal pre-encoded response.
fn response<'py>(
    py: &'py Python,
    resolution: Resolution,
    filters: views::Selectors,
    gzip: bool,
    costs: &mut timing::Costs,
) -> Result<Option<Object<'py>>> {
    let generation = match resolution {
        Resolution::Ready(generation) => generation,
        Resolution::Retry => {
            timing::retry();
            return py.json(&((), false)).map(Some);
        }
        Resolution::Unavailable => return Ok(None),
    };
    let Some(body) = views::encode(py, &generation, &filters, gzip, costs)? else {
        return Ok(None);
    };
    // Legacy dispatch formats non-string text payloads before _text. Both paths
    // carry bytes through _json, where the native send seam restores the MIME type.
    let flag = py.json(&false)?;
    let reply = py.arguments(&[&body, &flag])?;
    timing::representation(gzip);
    Ok(Some(reply))
}

/// Set a normal Keeper refusal for the original HTTP error dispatcher.
fn refuse<'py>(py: &'py Python, code: &str, message: &str) -> Result<Option<Object<'py>>> {
    let kind = py.module("plangraph.keeper.errors")?.attr("Refused")?;
    let refusal = kind.call(&[&py.text(code)?, &py.text(message)?], &[])?;
    unsafe { (py.0.set_exception)(kind.value, refusal.value) };
    Ok(None)
}

enum Resolution {
    Ready(Arc<Generation>),
    Retry,
    Unavailable,
}

/// What one request asks of the cache: how long it waits, the age it accepts, and the head of
/// its first read.
#[derive(Default)]
pub(in crate::keeper_policy) struct Ask {
    deadline: Option<Instant>,
    max_age: Option<Duration>,
    required: Option<Required>,
}

/// Identify the event head in the request's committed reader.
fn event_head<'py>(
    py: &'py Python,
    conn: &Object<'py>,
) -> SnapshotResult<'py, (u64, Option<String>)> {
    let anchor = py.module("plangraph.keeper.anchor")?;
    Ok(Exception::call(&anchor.attr("_head")?, &[conn], &[])?.decode_json()?)
}

/// Run a revision lookup while retaining Keeper's typed connection-loss exception.
fn revision_value<'py>(
    py: &'py Python,
    conn: &Object<'py>,
    sql: &str,
) -> SnapshotResult<'py, String> {
    let rows = Exception::call(&conn.attr("execute")?, &[&py.text(sql)?], &[])?;
    let row = Exception::call(&rows.attr("fetchone")?, &[], &[])?;
    Ok(py.decode(&row.method("__getitem__", &[&py.int(0)?])?)?)
}

/// Resolve a snapshot request or publication, closing its reader before encoding or waiting.
fn resolve<'py>(
    py: &'py Python,
    server: &Object<'py>,
    store: &Object<'py>,
    now: &Object<'py>,
    ask: &mut Ask,
    costs: &mut timing::Costs,
    close: impl FnOnce() -> SnapshotResult<'py, ()>,
) -> SnapshotResult<'py, Resolution> {
    let owner = cache::owner(py, server)?;
    let cache = owner.cache();
    let publication = server.attr("snapshot_publication")?;
    let conn = store.attr("conn")?;
    let (seq, hash) = event_head(py, &conn)?;
    let value = |sql: &str| revision_value(py, &conn, sql);
    let mark = match revision(value)? {
        Revision::Tracked(mark) => Some(mark),
        Revision::Legacy => Some(legacy_mark(value)?),
        Revision::Absent => None,
    };
    let head = Head(seq, hash, mark);
    if cache.regressed(&head, costs.reader_start) {
        close()?;
        server.method("fail", &[&py.text("snapshot committed head regressed")?])?;
        return Ok(Resolution::Unavailable);
    }
    if let Some(prior) = cache
        .observed()
        .filter(|prior| prior.0 > 0 && prior.0 < head.0)
    {
        let anchor = py.module("plangraph.keeper.anchor")?;
        let prior_hash: Option<String> = Exception::call(
            &anchor.attr("_hash_at")?,
            &[&conn, &py.json(&prior.0)?],
            &[],
        )?
        .decode_json()?;
        if prior_hash != prior.1 {
            close()?;
            server.method(
                "fail",
                &[&py.text("snapshot committed head lineage changed")?],
            )?;
            return Ok(Resolution::Unavailable);
        }
    }
    let required = ask.required.get_or_insert_with(|| Required::new(&head));
    let kept = ask
        .max_age
        .and_then(|age| cache.recent(&head, age))
        .or_else(|| cache.completed(required));
    if let Some(value) = kept {
        close()?;
        costs.cache = "hit";
        return Ok(Resolution::Ready(value));
    }
    let admission = cache.admit(&head);
    match admission {
        Admission::Hit(value) => {
            close()?;
            costs.cache = "hit";
            Ok(Resolution::Ready(value))
        }
        Admission::Build(build) => {
            costs.cache = "build";
            let started = Instant::now();
            let captured = cache::capture(store, &publication, &conn, now, &head);
            close()?;
            costs.build += started.elapsed();
            let generation = views::prepare(py, server, &publication, head, captured?, costs)?;
            Ok(Resolution::Ready(build.finish(generation)))
        }
        Admission::Wait(flight) => {
            close()?;
            costs.cache = "wait";
            let deadline = ask.deadline;
            let done = py.native(|| flight.wait(deadline));
            Ok(match done {
                Some(true) => cache
                    .completed(required)
                    .map_or(Resolution::Retry, Resolution::Ready),
                Some(false) if flight.head != head || cache.observed().as_ref() != Some(&head) => {
                    Resolution::Retry
                }
                _ => Resolution::Unavailable,
            })
        }
        Admission::Stale => {
            close()?;
            Ok(Resolution::Retry)
        }
        Admission::Lineage => {
            close()?;
            server.method(
                "fail",
                &[&py.text("snapshot committed head lineage changed")?],
            )?;
            Ok(Resolution::Unavailable)
        }
    }
}

/// Use finished facts from this MVCC view or run the direct read in that view.
fn read_finished<'py>(
    py: &'py Python,
    handler: &Object<'py>,
    server: &Object<'py>,
    original: &Object<'py>,
    args: &Object<'py>,
    kwargs: Raw,
    verb: &str,
) -> Result<Option<Object<'py>>> {
    let Some(store) = keyword(py, kwargs, c"store") else {
        return Ok(forward(original, args, kwargs));
    };
    if timing::handler(py).is_none_or(|current| current.value != handler.value) {
        return Ok(forward(original, args, kwargs));
    }
    let conn = store.attr("conn")?;
    let finished = probe(py, &conn, || {
        let mark = match revision(|sql| revision_value(py, &conn, sql))? {
            Revision::Tracked(mark) => Some(mark),
            Revision::Legacy => return Ok(None),
            Revision::Absent => None,
        };
        let (seq, hash) = event_head(py, &conn)?;
        let owner = cache::owner(py, server)?;
        Ok(owner.cache().finished(&Head(seq, hash, mark)))
    });
    let generation = match finished {
        Ok(Some(generation)) => generation,
        Ok(None) => return Ok(forward(original, args, kwargs)),
        Err(error) => return error.raise(),
    };
    let view = py.module("copy")?.method("copy", &[&store])?;
    let _scope = generation.reads.configure(&view, verb)?;
    let options = py.dict()?;
    options.method("__setitem__", &[&py.text("store")?, &view])?;
    Ok(forward(original, args, options.value))
}

/// Fence speculative SQL errors inside the request's existing repeatable-read transaction.
fn probe<'py, T>(
    py: &'py Python,
    conn: &Object<'py>,
    lookup: impl FnOnce() -> SnapshotResult<'py, Option<T>>,
) -> SnapshotResult<'py, Option<T>> {
    let execute = conn.attr("execute")?;
    let control = |sql: &str| Exception::call(&execute, &[&py.text(sql)?], &[]);
    // The PG adapter exposes this internal savepoint. A committed reader has no writer batch.
    control("SAVEPOINT keeper_batch_op")?;
    let result = match lookup() {
        Ok(result) => result,
        Err(error) if error.connection_lost(py)? => return Err(error),
        Err(_) => {
            control("ROLLBACK TO SAVEPOINT keeper_batch_op")?;
            None
        }
    };
    control("RELEASE SAVEPOINT keeper_batch_op")?;
    Ok(result)
}
