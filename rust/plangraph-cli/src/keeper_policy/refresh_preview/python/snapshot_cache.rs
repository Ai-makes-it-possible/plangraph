//! Install the native cache on Keeper's existing authenticated HTTP and writer paths.
mod bridge;
pub(in crate::keeper_policy) mod cache;
mod projection;
mod timing;
use bridge::{forward, keyword, keywords, run_gate, wrap, Exception, SnapshotResult};
pub(in crate::keeper_policy) mod views;

use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use cache::{Admission, Generation, Head, HTTP_WAIT};
use std::{ptr, sync::Arc, time::Instant};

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
        let Some(handler) = timing::handler(py) else {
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
        if py.decode(&args.tuple_at(1)?)? != "snapshot"
            || !server.attr_or_none("read_path")?.truth()?
        {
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
        let mut costs = timing::Costs::new();
        costs.reader_start = timing::start().unwrap_or(costs.reader_start);
        let deadline = timing::deadline().unwrap_or_else(|| Instant::now() + HTTP_WAIT);
        let result = if let Some(store) = store {
            let manager = handler.attr("_native_snapshot_reader")?;
            let generated = resolve(
                py,
                &server,
                &store,
                &now,
                Some(deadline),
                &mut costs,
                || Exception::call(&manager.attr("gen")?.attr("close")?, &[], &[]).map(drop),
            );
            generated.and_then(|resolution| {
                response(py, resolution, filters, &mut costs).map_err(Into::into)
            })
        } else {
            without_writer_lock(py, &server, || {
                Ok((|| {
                    let generated =
                        match committed(py, &server, Some(&now), Some(deadline), &mut costs) {
                            Err(error) if error.report_reader_loss(&handler)? => {
                                Resolution::Unavailable
                            }
                            result => result?,
                        };
                    Ok(response(py, generated, filters, &mut costs)?)
                })())
            })?
        };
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
    let Some(body) = views::encode(py, &generation, &filters, costs)? else {
        return Ok(None);
    };
    // Legacy dispatch formats non-string text payloads before _text. Both paths
    // carry bytes through _json, where the native send seam restores the MIME type.
    let flag = py.json(&false)?;
    py.arguments(&[&body, &flag]).map(Some)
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

/// Close the read view in every branch before building bytes, waiting, or sending.
fn resolve<'py>(
    py: &'py Python,
    server: &Object<'py>,
    store: &Object<'py>,
    now: &Object<'py>,
    deadline: Option<Instant>,
    costs: &mut timing::Costs,
    close: impl FnOnce() -> SnapshotResult<'py, ()>,
) -> SnapshotResult<'py, Resolution> {
    let owner = cache::owner(py, server)?;
    let cache = owner.cache();
    let publication = server.attr("snapshot_publication")?;
    let conn = store.attr("conn")?;
    let anchor = py.module("plangraph.keeper.anchor")?;
    let (seq, hash) = Exception::call(&anchor.attr("_head")?, &[&conn], &[])?.decode_json()?;
    // Keeps a lost reader session as Keeper's own exception, which answers 503.
    let mark = super::deployment::mark(|sql| -> SnapshotResult<'py, String> {
        let rows = Exception::call(&conn.attr("execute")?, &[&py.text(sql)?], &[])?;
        let row = Exception::call(&rows.attr("fetchone")?, &[], &[])?;
        Ok(py.decode(&row.method("__getitem__", &[&py.int(0)?])?)?)
    })?;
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
            let (graph, hosts) = captured?;
            let generation = views::prepare(py, server, &publication, head, &graph, &hosts, costs)?;
            Ok(Resolution::Ready(build.finish(generation)))
        }
        Admission::Wait(flight) => {
            close()?;
            costs.cache = "wait";
            let done = py.native(|| flight.wait(deadline));
            Ok(match done {
                Some(true) => cache
                    .completed(&head)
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

/// Sample a separate committed reader for file callers and mutable oversight credentials.
fn committed<'py>(
    py: &'py Python,
    server: &Object<'py>,
    now: Option<&Object<'py>>,
    deadline: Option<Instant>,
    costs: &mut timing::Costs,
) -> SnapshotResult<'py, Resolution> {
    let none = py.module("builtins")?.attr("None")?;
    let yes = py.module("builtins")?.attr("True")?;
    costs.reader_start = Instant::now();
    let manager = Exception::call(&server.attr("read_store")?, &[], &[("defer_audit", &yes)])?;
    let store = Exception::call(&manager.attr("__enter__")?, &[], &[])?;
    let closed = std::cell::Cell::new(false);
    let close = || {
        closed.set(true);
        Exception::call(&manager.attr("__exit__")?, &[&none, &none, &none], &[]).map(drop)
    };
    let result = (|| {
        let sampled;
        let now = if let Some(now) = now {
            now
        } else {
            sampled = authorize(py, &store, &server.attr("system")?)?
                .map_or_else(|| Exception::take(py).and_then(Err), Ok)?;
            &sampled
        };
        resolve(py, server, &store, now, deadline, costs, close)
    })();
    if !closed.get() {
        close()?;
    }
    result
}

/// Suspend an owned single-depth timed writer lock using the existing lock accounting.
fn without_writer_lock<T>(
    py: &Python,
    server: &Object<'_>,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let lock = server.attr("lock")?;
    if !lock.method("_is_owned", &[])?.truth()? {
        return work();
    }
    let timing = py.module("plangraph.keeper.timing")?;
    let timer = timing.attr("_request_timer")?.method("get", &[])?;
    if timer.attr_or_none("lock")?.value != lock.value
        || lock.method("depth", &[])?.decode_json::<u32>()? != 1
        || server
            .attr("store")?
            .attr("conn")?
            .attr("in_transaction")?
            .truth()?
    {
        return Err(
            "configured snapshot requires a committed single-depth request or no request lock"
                .into(),
        );
    }
    py.with(&timing.method("outside_request_lock", &[&lock])?, |_| {
        work()
    })
}

/// Publish a reusable artifact through the existing writer scheduling and retry paths.
unsafe extern "C" fn write(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let server = args.tuple_at(0)?;
        if !server.attr_or_none("read_path")?.truth()? {
            return Ok(forward(&original, &args, ptr::null_mut()));
        }
        let mut costs = timing::Costs::new();
        let result = without_writer_lock(py, &server, || {
            Ok((|| -> SnapshotResult<'_, ()> {
                let publication = server.attr("snapshot_publication")?;
                // Ticket order is read order only while one writer at a time holds both.
                let (ticket, artifact) = py.with(&publication.attr("capture")?, |_| {
                    Ok((|| -> SnapshotResult<'_, _> {
                        let ticket = py.with(&publication.attr("lock")?, |_| {
                            publication.method("reserve", &[])
                        })?;
                        loop {
                            match committed(py, &server, None, None, &mut costs) {
                                Ok(Resolution::Ready(artifact)) => break Ok((ticket, artifact)),
                                Ok(Resolution::Retry) => continue,
                                Ok(Resolution::Unavailable) => {
                                    break Err("snapshot generation unavailable".into())
                                }
                                // The reaper stops Keeper on ConnectionLost, which means the writer.
                                Err(error) if error.connection_lost(py)? => {
                                    break Err("snapshot reader session lost".into())
                                }
                                Err(error) => break Err(error),
                            }
                        }
                    })())
                })??;
                costs.bytes = cache::publish(py, &server, &publication, &ticket, &artifact)?;
                Ok(())
            })())
        });
        costs.emit_file(matches!(result, Ok(Ok(()))));
        if let Err(error) = result? {
            return error.raise();
        }
        py.module("builtins")?.attr("None").map(Some)
    })
}
