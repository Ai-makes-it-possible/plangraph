//! Sample a committed reader outside the writer lock, for HTTP and for the snapshot file.
use super::{
    authorize,
    bridge::{forward, Exception, SnapshotResult},
    publish::publish,
    resolve, timing, Ask, Object, Python, Raw, Resolution, Result,
};
use crate::keeper_policy::refresh_preview::python::batch::invoke;
use std::{ptr, time::Instant};

/// Sample a separate committed reader for file callers and mutable oversight credentials.
pub(super) fn committed<'py>(
    py: &'py Python,
    server: &Object<'py>,
    now: Option<&Object<'py>>,
    ask: &mut Ask,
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
        resolve(py, server, &store, now, ask, costs, close)
    })();
    if !closed.get() {
        close()?;
    }
    result
}

/// Suspend an owned single-depth timed writer lock using the existing lock accounting.
pub(super) fn without_writer_lock<T>(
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
pub(super) unsafe extern "C" fn write(original: Raw, args: Raw) -> Raw {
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
                        let mut ask = Ask::default();
                        loop {
                            match committed(py, &server, None, &mut ask, &mut costs) {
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
                costs.bytes = publish(py, &server, &publication, &ticket, &artifact)?;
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
