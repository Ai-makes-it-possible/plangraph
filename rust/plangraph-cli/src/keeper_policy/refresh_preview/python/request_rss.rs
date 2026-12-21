//! Add process RSS samples to Keeper's existing per-verb request timing record.
use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};

static ENTER: MethodDef = method(c"native_timing_enter", enter);
static EMIT: MethodDef = method(c"native_timing_emit", emit);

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
    let wrapped = py.scoped_callable(&ENTER, &timer.attr("__enter__")?)?;
    let descriptor = py.object(
        unsafe { (py.0.instance_method)(wrapped.value) },
        "timing method",
    )?;
    timer.set("__enter__", &descriptor)?;
    timing.set("_emit", &py.scoped_callable(&EMIT, &timing.attr("_emit")?)?)?;
    timer.set("_native_rss", &py.module("builtins")?.attr("True")?)
}

/// Sample before the request takes the global lock and retain the sample in its timing context.
unsafe extern "C" fn enter(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let timer = args.tuple_at(0)?;
        let sample = (py.decode(&timer.attr("event")?)? == "request_timing"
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

/// Append the signed delta to the same queued line the original emitter produced.
unsafe extern "C" fn emit(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let args = [
            args.tuple_at(0)?,
            args.tuple_at(1)?,
            args.tuple_at(2)?,
            args.tuple_at(3)?,
            args.tuple_at(4)?,
        ];
        let parts = &args[4];
        let sample = parts
            .attr("_rss_kib")
            .and_then(|value| value.decode_json::<i64>())
            .ok();
        let result = original
            .call_preserving_error(&[&args[0], &args[1], &args[2], &args[3], parts], || Ok(()))?;
        if result.is_some() {
            if let Some(delta) = sample.and_then(|before| rss_kib().map(|after| after - before)) {
                let _ = append(py, parts, delta);
            }
        }
        Ok(result)
    })
}

/// Change the queued request timing line without changing the existing emission policy.
fn append(py: &Python, parts: &Object<'_>, delta: i64) -> Result<()> {
    let pending = parts.attr("pending")?;
    let last = py.int(-1)?;
    let line = py.decode(&pending.method("__getitem__", &[&last])?)?;
    if line.starts_with("keeper: request_timing ") {
        pending.method(
            "__setitem__",
            &[&last, &py.text(&format!("{line} rss_delta_kib={delta}"))?],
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
