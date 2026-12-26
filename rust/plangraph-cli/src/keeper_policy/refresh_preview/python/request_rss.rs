//! Add native measurements to Keeper's existing per-verb request timing record.
use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

use crate::oversight::checks::keeper_latency::DEFINITION_VERBS;

thread_local! {
    static HANDLER_STARTED: Cell<Option<Instant>> = const { Cell::new(None) };
}

static HANDLE: MethodDef = method(c"native_request_boundary", handle);
static ENTER: MethodDef = method(c"native_timing_enter", enter);
static EMIT: MethodDef = method(c"native_timing_emit", emit);

/// Accumulate spec observation time across attempts in the current request.
pub(super) fn note_spec_preflight(
    py: &Python,
    timing: &Object<'_>,
    elapsed: Duration,
) -> Result<()> {
    let builtins = py.module("builtins")?;
    let parts = timing
        .attr("_context")?
        .call(&[], &[("get", &builtins.attr("True")?)])?;
    if parts.value != builtins.attr("None")?.value {
        let field = "_spec_preflight_ms";
        let previous = parts
            .attr_or_none(field)?
            .decode_json::<Option<u64>>()?
            .unwrap_or(0);
        let elapsed = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        parts.set(field, &py.json(&previous.saturating_add(elapsed))?)?;
    }
    Ok(())
}

fn request_event(py: &Python, event: &Object<'_>) -> Result<bool> {
    let builtins = py.module("builtins")?;
    Ok(
        builtins.method("type", &[event])?.value == builtins.attr("str")?.value
            && py
                .text("request_timing")?
                .method("__eq__", &[event])?
                .truth()?,
    )
}

/// Install once in the daemon interpreter and leave non-request records unchanged.
pub(super) fn install(py: &Python) -> Result<()> {
    let timing = py.module("plangraph.keeper.timing")?;
    let timer = timing.attr("RequestTimer")?;
    let ready = py
        .module("builtins")?
        .method("hasattr", &[&timer, &py.text("_native_rss")?])?;
    if ready.truth()? {
        return Ok(());
    }
    let handler = py.module("plangraph.keeper.api")?.attr("KeeperHandler")?;
    py.bind_method(&handler, "_handle", &HANDLE)?;
    let added = py
        .module("builtins")?
        .method("frozenset", &[&py.json(&DEFINITION_VERBS)?])?;
    timing.set(
        "_LATENCY_VERBS",
        &timing.attr("_LATENCY_VERBS")?.method("__or__", &[&added])?,
    )?;
    let wrapped = py.scoped_callable(&ENTER, &timer.attr("__enter__")?)?;
    let descriptor = py.object(
        unsafe { (py.0.instance_method)(wrapped.value) },
        "timing method",
    )?;
    timer.set("__enter__", &descriptor)?;
    timing.set("_emit", &py.scoped_callable(&EMIT, &timing.attr("_emit")?)?)?;
    timer.set("_native_rss", &py.module("builtins")?.attr("True")?)
}

/// Measure from entry to the HTTP handler, before it can wait for authentication.
unsafe extern "C" fn handle(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |_py, original, args| {
        let previous = HANDLER_STARTED.replace(Some(Instant::now()));
        let result = (|| {
            original.call_preserving_error(&[&args.tuple_at(0)?, &args.tuple_at(1)?], || Ok(()))
        })();
        HANDLER_STARTED.set(previous);
        result
    })
}

/// Sample before the request takes the global lock and retain the sample in its timing context.
unsafe extern "C" fn enter(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let timer = args.tuple_at(0)?;
        let sample = (request_event(py, &timer.attr("event")?)?
            && timer.attr("verb")?.truth()?
            && timer.attr("log_timing")?.truth()?)
        .then(rss_kib)
        .flatten();
        let result = original.call_preserving_error(&[&timer], || Ok(()))?;
        if result.is_some() {
            if let Some(sample) = sample {
                let _ = timer
                    .attr("parts")
                    .and_then(|parts| parts.set("_rss_kib", &py.json(&sample)?));
            }
        }
        Ok(result)
    })
}

/// Append native measurements to the same queued line the original emitter produced.
unsafe extern "C" fn emit(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let args = [
            args.tuple_at(0)?,
            args.tuple_at(1)?,
            args.tuple_at(2)?,
            args.tuple_at(3)?,
            args.tuple_at(4)?,
        ];
        let forward = || {
            original
                .call_preserving_error(&[&args[0], &args[1], &args[2], &args[3], &args[4]], || {
                    Ok(())
                })
        };
        if !request_event(py, &args[0])? {
            return forward();
        }
        let parts = &args[4];
        let builtins = py.module("builtins")?;
        let sample = parts.attr_or_none("_rss_kib")?;
        let before = if builtins.method("type", &[&sample])?.value == builtins.attr("int")?.value {
            let mut overflow = 0;
            let sample = unsafe { (py.0.integer_value)(sample.value, &mut overflow) };
            (overflow == 0 && sample >= 0).then_some(sample)
        } else {
            None
        };
        let spec_ms = parts
            .attr_or_none("_spec_preflight_ms")?
            .decode_json::<Option<u64>>()
            .ok()
            .flatten();
        let client_ms = HANDLER_STARTED
            .get()
            .map(|start| start.elapsed().as_millis());
        if before.is_none() && spec_ms.is_none() && client_ms.is_none() {
            return forward();
        }
        let pending = parts.attr_or_none("pending")?;
        if builtins.method("type", &[&pending])?.value != builtins.attr("list")?.value {
            return forward();
        }
        let count = pending.method("__len__", &[])?.decode_json::<i64>()?;
        let result = forward()?;
        if result.is_some() && pending.method("__len__", &[])?.decode_json::<i64>()? > count {
            use std::fmt::Write as _;
            let mut suffix = String::new();
            if let Some((before, after)) = before.zip(rss_kib()) {
                write!(suffix, " rss_delta_kib={}", after - before).unwrap();
            }
            if let Some(ms) = spec_ms {
                write!(suffix, " spec_preflight_ms={ms}").unwrap();
            }
            if let Some(ms) = client_ms {
                write!(suffix, " client_ms={ms}").unwrap();
            }
            if !suffix.is_empty() {
                append(py, &pending, count, &suffix)?;
            }
        }
        Ok(result)
    })
}

/// Append fields only to the line newly queued by the original emitter.
fn append(py: &Python, pending: &Object<'_>, index: i64, suffix: &str) -> Result<()> {
    let index = py.int(index as _)?;
    let line = py.decode(&pending.method("__getitem__", &[&index])?)?;
    if line.starts_with("keeper: request_timing ") {
        pending.method(
            "__setitem__",
            &[&index, &py.text(&format!("{line}{suffix}"))?],
        )?;
    }
    Ok(())
}

/// Read the Linux process resident size in KiB. Missing samples leave the original timing intact.
fn rss_kib() -> Option<i64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: i64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    let bytes = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    (bytes > 0)
        .then(|| pages.checked_mul(bytes).map(|bytes| bytes / 1024))
        .flatten()
}

/// Suppressed requests and maintenance timings must leave stderr and queued lines alone.
#[cfg(test)]
pub(in super::super) fn exercise_emissions<'py>(py: &'py Python) -> Result<()> {
    let timing = py.module("plangraph.keeper.timing")?;
    let sys = py.module("sys")?;
    let stderr = sys.attr("stderr")?;
    let capture = py.module("io")?.method("StringIO", &[])?;
    sys.set("stderr", &capture)?;
    let result = (|| {
        install(py)?;
        let parts = timing.method("_Parts", &[])?;
        let pending = py.json(&Vec::<String>::new())?;
        let zero = py.int(0)?;
        let request = py.text("request_timing")?;
        let write = py.text("write")?;
        let parts_class = timing.attr("_Parts")?;
        let writer = py.text("writer_timing")?;
        let emit = |event: &Object<'py>, parts: &Object<'py>| {
            timing.method("_emit", &[event, &write, &zero, &zero, parts])
        };
        parts.set("pending", &pending)?;
        let unsampled = parts_class.call(&[], &[])?;
        unsampled.set("pending", &pending)?;
        emit(&writer, &unsampled)?;
        parts.set("_rss_kib", &zero)?;
        parts.set("verb", &py.text("quiet_fixture")?)?;
        assert_eq!(pending.method("__len__", &[])?.decode_json::<usize>()?, 1);
        // A suppressed event must not annotate an earlier queued request.
        pending.method("clear", &[])?;
        let previous = "keeper: request_timing fixture";
        pending.method("append", &[&py.text(previous)?])?;
        emit(&request, &parts)?;
        assert_eq!(pending.decode_json::<Vec<String>>()?, [previous]);
        pending.method("clear", &[])?;
        emit(&request, &parts)?;
        assert!(pending.decode_json::<Vec<String>>()?.is_empty());
        parts.set("pending", &py.module("builtins")?.attr("None")?)?;
        emit(&request, &parts)?;
        parts.set("pending", &py.text("not a list")?)?;
        emit(&request, &parts)?;
        parts.set("pending", &pending)?;
        parts.set("verb", &py.text("close_merged_auto")?)?;
        parts.set("total_ms", &zero)?;
        let invalid_event = py.json(&Vec::<String>::new())?;
        emit(&invalid_event, &parts)?;
        assert!(pending.decode_json::<Vec<String>>()?.is_empty());
        let builtins = py.module("builtins")?;
        for invalid in [
            builtins.attr("True")?,
            py.json(&1.5)?,
            py.text("bad sample")?,
            builtins.method("object", &[])?,
            builtins.method("int", &[&py.text("18446744073709551616")?])?,
        ] {
            parts.set("_rss_kib", &invalid)?;
            emit(&request, &parts)?;
            let lines = pending.decode_json::<Vec<String>>()?;
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(!lines[0].contains("rss_delta_kib="), "{lines:?}");
            pending.method("clear", &[])?;
        }
        parts.set("_rss_kib", &zero)?;
        emit(&request, &parts)?;
        if cfg!(target_os = "linux") {
            let lines = pending.decode_json::<Vec<String>>()?;
            assert_eq!(lines.len(), 1);
            assert!(lines[0].contains(" rss_delta_kib="), "{lines:?}");
        }
        pending.method("clear", &[])?;
        unsampled.set("verb", &py.text("ready")?)?;
        unsampled.set("total_ms", &zero)?;
        unsampled.set("_spec_preflight_ms", &py.int(12)?)?;
        emit(&request, &unsampled)?;
        let lines = pending.decode_json::<Vec<String>>()?;
        assert_eq!(lines.len(), 1);
        assert!(lines[0].ends_with(" spec_preflight_ms=12"), "{lines:?}");
        pending.method("clear", &[])?;
        unsampled.set("verb", &py.text("create_items")?)?;
        HANDLER_STARTED.set(Some(Instant::now() - Duration::from_secs(16)));
        let emitted = emit(&request, &unsampled);
        HANDLER_STARTED.set(None);
        emitted?;
        let lines = pending.decode_json::<Vec<String>>()?;
        assert_eq!(lines.len(), 1, "{lines:?}");
        let client_ms = lines[0]
            .rsplit_once(" client_ms=")
            .unwrap()
            .1
            .parse::<u64>()
            .unwrap();
        assert!(client_ms >= 16_000, "{lines:?}");
        let messages = py.decode(&capture.method("getvalue", &[])?)?;
        assert!(messages.is_empty(), "{messages}");
        Ok(())
    })();
    sys.set("stderr", &stderr)?;
    result
}
