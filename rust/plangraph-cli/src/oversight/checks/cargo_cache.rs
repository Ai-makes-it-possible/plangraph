use super::{Context, Observation};
#[cfg(target_os = "linux")]
use crate::oversight::finding::{Severity, Signal};
use serde_json::Value;

pub(super) const ID: &str = "cargo.cache";

/// Observe the host service once without starting it and publish its lifetime counters.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let host = pg_worker_core::cargo_pool::host_name();
    #[cfg(target_os = "linux")]
    if pg_worker_core::compiler_cache::directory(ctx.home).is_some() {
        let stats = pg_worker_core::compiler_cache::stats(ctx.home).inspect_err(|error| {
            println!("cargo.cache host={host} hit_rate=unavailable errors=unavailable {error}");
        })?;
        let rate = stats
            .hit_rate()
            .map_or_else(|| "n/a".into(), |rate| format!("{rate:.1}%"));
        let errors = stats.errors();
        let line = format!(
            "cargo.cache host={host} hit_rate={rate} hits={} misses={} errors={errors}",
            stats.hits, stats.misses
        );
        println!("{line}");
        let data = serde_json::json!({
            "hits": stats.hits,
            "misses": stats.misses,
            "hit_rate_percent": stats.hit_rate(),
            "cache_errors": stats.cache_errors,
            "read_errors": stats.read_errors,
            "write_errors": stats.write_errors,
            "timeouts": stats.timeouts,
            "errors": errors,
        });
        let signals = (errors > 0).then(|| {
            let mut signal = Signal::new("", Severity::Warn, &line);
            signal.evidence = data.clone();
            signal
        });
        return Ok(Observation {
            signals: signals.into_iter().collect(),
            data,
            complete: true,
            blind: None,
        });
    }
    let _ = ctx;
    println!("cargo.cache host={host} hit_rate=unavailable errors=unavailable unconfigured");
    Ok(Observation {
        signals: Vec::new(),
        data: Value::Null,
        complete: true,
        blind: None,
    })
}
