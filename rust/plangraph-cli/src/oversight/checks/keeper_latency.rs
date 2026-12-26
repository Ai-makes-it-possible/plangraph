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
/// The API routes used by `keeper define` for creates and edits.
pub(crate) const DEFINITION_VERBS: [&str; 2] = ["create_items", "edit_definition"];
const CLAIMS: [&str; 2] = ["claim", "claim_batch"];
const DEFAULT_CLAIM_PREFLIGHT_MS: i64 = 30_000;
const CLAIM_COMMIT_MARGIN_MS: i64 = 15_000;

/// Read a named field from a keeper timing line.
fn field<'a>(fields: &'a str, name: &str) -> Option<&'a str> {
    fields
        .split_whitespace()
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
}

/// Read total handler time when available, or dispatch time from an older daemon.
fn request(message: &str) -> Option<(&str, i64)> {
    let fields = message.strip_prefix("keeper: request_timing ")?;
    let elapsed = field(fields, "client_ms").or_else(|| field(fields, "total_ms"))?;
    Some((field(fields, "verb")?, elapsed.parse().ok()?))
}

/// An auth wait alone can exceed the deadline even when dispatch never starts.
fn auth_wait(message: &str) -> Option<(&str, i64)> {
    let fields = message.strip_prefix("keeper: lock_wait ")?;
    (field(fields, "phase")? == "auth").then_some(())?;
    Some((
        field(fields, "waiter")?,
        field(fields, "wait_ms")?.parse().ok()?,
    ))
}

/// Claims use the advertised preflight budget plus the client's fixed commit margin.
fn claim_limit(ctx: &Context<'_>) -> i64 {
    let budget = ctx
        .probe
        .http_get("v1/health", false)
        .ok()
        .and_then(|body| serde_json::from_slice::<Value>(&body).ok())
        .and_then(|row| row["claim_preflight_s"].as_f64())
        .filter(|seconds| *seconds > 0.0)
        .map(|seconds| (seconds * 1000.0) as i64)
        .unwrap_or(DEFAULT_CLAIM_PREFLIGHT_MS);
    budget.saturating_add(CLAIM_COMMIT_MARGIN_MS)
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
    let mut slowest = BTreeMap::<String, (i64, i64)>::new();
    let mut claim_limit_ms = None;
    let mut damaged = 0;
    let journal = ctx.probe.lines("journalctl", &JOURNAL, &mut |line| {
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            damaged += 1;
            return Ok(());
        };
        if let Some(message) = row["MESSAGE"].as_str() {
            let timed = request(message);
            if let Some((verb, total)) = timed {
                if SAMPLED.contains(&verb) {
                    sampled.push(total);
                }
            }
            if let Some((verb, total)) = timed.or_else(|| auth_wait(message)) {
                let limit = if CLAIMS.contains(&verb) {
                    *claim_limit_ms.get_or_insert_with(|| claim_limit(ctx))
                } else if DEFINITION_VERBS.contains(&verb) {
                    ctx.check.limit
                } else {
                    return Ok(());
                };
                if total > limit {
                    let worst = slowest.entry(verb.to_owned()).or_insert((total, limit));
                    worst.0 = total.max(worst.0);
                }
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
        .map(|(verb, (total, limit))| {
            let mut signal = Signal::new(
                &verb,
                Severity::Urgent,
                &format!("keeper {verb} took {total} ms, above the client bound of {limit} ms"),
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
        observe_with_budget(journal, None)
    }

    /// Run the journal check against an optional advertised preflight budget.
    fn observe_with_budget(journal: Option<String>, budget: Option<u32>) -> Observation {
        let config = Config::parse(BUILTIN).unwrap();
        let check = config.check.iter().find(|row| row.id == ID).unwrap();
        assert_eq!(check.limit, 15_000, "the client waits 15 s");
        let mut probe = FakeProbe::default();
        probe.file("/proc/loadavg", 1, 0, "12.5 1 1 1/1 1\n");
        if let Some(budget) = budget {
            probe.http.insert(
                "v1/health".into(),
                serde_json::to_vec(&json!({"claim_preflight_s":budget})).unwrap(),
            );
        }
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
        journal.push(line("edit_definition", 16_000));
        journal.push(line("create_items", 20_000));
        journal.push(line("claim", 30_000));
        journal.push(line("claim_batch", 46_000));
        journal.push(line("close_merged", 90_000));
        let seen = observe(Some(journal.join("\n")));
        assert_eq!(
            seen.data,
            json!({"at":7,"samples":102,"p95_ms":97,"load1":12.5})
        );
        assert!(seen.complete && seen.blind.is_none());
        assert_eq!(
            seen.signals
                .iter()
                .map(|signal| signal.subject.as_str())
                .collect::<Vec<_>>(),
            ["claim_batch", "create_items", "edit_definition"]
        );
    }

    /// Dispatch took six seconds, but the client already waited ten before dispatch.
    #[test]
    fn the_client_deadline_includes_authentication_wait() {
        let timing =
            line("create_items", 6_000).replace("total_ms=6000", "total_ms=6000 client_ms=16000");
        let seen = observe(Some(timing));
        assert_eq!(seen.signals.len(), 1);
        assert_eq!(seen.signals[0].evidence["total_ms"], 16_000);
    }

    /// Compare claim rows with a non-default health budget and detect a stand-alone auth wait.
    #[test]
    fn claims_use_the_advertised_budget() {
        let auth =
            json!({"MESSAGE":"keeper: lock_wait phase=auth waiter=claim_batch wait_ms=76000"});
        let journal = [line("claim", 74_000), auth.to_string()].join("\n");
        let seen = observe_with_budget(Some(journal), Some(60));
        assert_eq!(seen.signals.len(), 1);
        assert_eq!(seen.signals[0].subject, "claim_batch");
        assert_eq!(seen.signals[0].evidence["total_ms"], 76_000);
    }

    #[test]
    fn an_unreadable_journal_is_blind_not_quiet() {
        let seen = observe(None);
        assert!(!seen.complete);
        assert!(seen.blind.unwrap().starts_with("keeper journal unreadable"));
    }
}
