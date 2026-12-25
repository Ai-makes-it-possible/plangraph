//! `keeper.latency`: the keeper's request latency of the last hour beside this computer's load,
//! and an urgent finding when a claim or define took longer than the client waits. The check's
//! limit is that client bound in milliseconds.

use super::{Context, Observation};
use crate::oversight::finding::{Severity, Signal};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

pub(super) const ID: &str = "keeper.latency";

const JOURNAL: [&str; 8] = [
    "--user",
    "-u",
    "plangraph-keeper.service",
    "--since",
    "-60min",
    "--output=json",
    "--output-fields=MESSAGE",
    "--no-pager",
];
/// Verbs the keeper logs at every duration, so their percentile is over all their requests.
const SAMPLED: [&str; 9] = [
    "claim",
    "claim_batch",
    "heartbeat",
    "heartbeat_batch",
    "messages",
    "ready",
    "set_priority",
    "show",
    "snapshot",
];
const BOUNDED: [&str; 3] = ["claim", "claim_batch", "define"];

/// The verb and total duration of one timing line of the keeper's journal.
fn request(message: &str) -> Option<(&str, i64)> {
    let fields = message.strip_prefix("keeper: request_timing ")?;
    let field = |name: &str| {
        fields
            .split_whitespace()
            .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
    };
    Some((field("verb")?, field("total_ms")?.parse().ok()?))
}

fn load1(ctx: &Context<'_>) -> Option<f64> {
    let read = ctx
        .probe
        .file_chunk(Path::new("/proc/loadavg"), None, 0)
        .ok()??;
    let text = String::from_utf8(read.bytes).ok()?;
    pg_worker_core::host_probe::parse_loadavg(&text)
        .ok()
        .map(|load| load.0)
}

/// Read the last hour of the keeper's journal and judge it.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let mut sampled = Vec::new();
    let mut slowest = BTreeMap::<String, i64>::new();
    let mut damaged = 0;
    let journal = ctx.probe.lines("journalctl", &JOURNAL, &mut |line| {
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            damaged += 1;
            return Ok(());
        };
        if let Some((verb, total)) = row["MESSAGE"].as_str().and_then(request) {
            if SAMPLED.contains(&verb) {
                sampled.push(total);
            }
            if BOUNDED.contains(&verb) && total > ctx.check.limit {
                let worst = slowest.entry(verb.to_owned()).or_default();
                *worst = total.max(*worst);
            }
        }
        Ok(())
    });
    let load = load1(ctx);
    let blind = match journal {
        Err(error) => Some(format!("keeper journal unreadable: {error}")),
        Ok(()) if damaged > 0 => Some(format!("{damaged} keeper journal rows are unreadable")),
        Ok(()) => load.is_none().then(|| "load unreadable".to_owned()),
    };
    sampled.sort_unstable();
    let p95 = sampled.get((sampled.len() * 95).div_ceil(100).saturating_sub(1));
    let data = json!({"at": ctx.now, "samples": sampled.len(), "p95_ms": p95, "load1": load});
    let signals = slowest
        .into_iter()
        .map(|(verb, total)| {
            let mut signal = Signal::new(
                &verb,
                Severity::Urgent,
                &format!(
                    "keeper {verb} took {total} ms, above the client bound of {} ms",
                    ctx.check.limit
                ),
            );
            signal.evidence = json!({"total_ms": total, "load1": load, "p95_ms": p95});
            signal
        })
        .collect();
    Ok(Observation {
        signals,
        data,
        complete: blind.is_none(),
        blind,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oversight::{
        config::{Config, BUILTIN},
        probe_fake::FakeProbe,
    };

    fn observe(journal: Option<String>) -> Observation {
        let config = Config::parse(BUILTIN).unwrap();
        let check = config.check.iter().find(|row| row.id == ID).unwrap();
        assert_eq!(check.limit, 15_000, "the client waits 15 s");
        let mut probe = FakeProbe::default();
        probe.file("/proc/loadavg", 1, 0, "12.5 1 1 1/1 1\n");
        if let Some(journal) = journal {
            let query = format!("journalctl {}", JOURNAL.join(" "));
            probe.commands.insert(query, (0, journal));
        }
        let home = tempfile::tempdir().unwrap();
        let env = Default::default();
        let roles = Default::default();
        evaluate(&Context {
            check,
            config: &config,
            probe: &probe,
            env: &env,
            home: home.path(),
            host: "alpha",
            roles: &roles,
            prior: Value::Null,
            now: 7,
            heartbeat_age: None,
        })
        .unwrap()
    }

    fn line(verb: &str, total: i64) -> String {
        let message = format!(
            "keeper: request_timing kind=write wait_ms=1 hold_ms=2 verb={verb} total_ms={total} \
             query_ms=0 snapshot_write_ms=0"
        );
        json!({"MESSAGE": message}).to_string()
    }

    #[test]
    fn the_row_has_p95_and_load_and_a_slow_claim_or_define_alerts() {
        let mut journal: Vec<_> = (1..=100).map(|ms| line("heartbeat", ms)).collect();
        journal.push(line("define", 16_000));
        journal.push(line("define", 20_000));
        journal.push(line("close_merged", 90_000));
        let seen = observe(Some(journal.join("\n")));
        assert_eq!(
            seen.data,
            json!({"at":7,"samples":100,"p95_ms":95,"load1":12.5})
        );
        assert!(seen.complete && seen.blind.is_none());
        assert_eq!(seen.signals.len(), 1);
        assert_eq!(
            seen.signals[0].evidence,
            json!({"total_ms":20_000,"load1":12.5,"p95_ms":95})
        );
    }

    #[test]
    fn an_unreadable_journal_is_blind_not_quiet() {
        let seen = observe(None);
        assert!(!seen.complete);
        assert!(seen.blind.unwrap().starts_with("keeper journal unreadable"));
    }
}
