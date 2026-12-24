//! The Keeper's ended attempts for feeder admission, and whether this login sees all of them.
use super::{deadline::DEADLINE, same_host, selection::family, Policy, Transport};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

#[derive(Clone, Debug, Default)]
pub struct Fleet {
    pub known: bool,
    pub error: Option<String>,
    pub host_recent: Vec<String>,
    pub host_ok_24h: usize,
    pub barren_families: BTreeMap<String, usize>,
    /// Tokens of the attempts that ended within the last hour.
    pub tokens_last_hour: u64,
    /// Why that sum is not the total; only a token budget asks.
    pub total_unknown: Option<String>,
    /// Why the rows may not be the whole history, so no count of failures holds either.
    pub history_unknown: Option<String>,
    /// Run ids of ended attempts that report their tokens; their start estimate no longer counts.
    pub reported_runs: BTreeSet<String>,
}

fn unavailable(error: String) -> Fleet {
    Fleet {
        known: true,
        error: Some(error),
        ..Fleet::default()
    }
}

/// One Keeper read under `end`, or else under the tick's own cutoff.
fn ask(keeper: &dyn Transport, verb: &str, end: Option<Instant>) -> Result<Value, String> {
    match end {
        Some(end) => keeper.call_before(verb, None, Some(end)),
        None => keeper.call(verb, None),
    }
}

/// The Keeper answers a login that is held to some projects with their attempts only; only a
/// login without such a list sees what every project used.
fn history_unknown(keeper: &dyn Transport, end: Option<Instant>) -> Result<Option<String>, String> {
    match ask(keeper, "whoami?fmt=json", end) {
        Ok(principal) => Ok(
            (!principal["projects"].as_array().is_some_and(Vec::is_empty))
                .then(|| "this login does not see the attempts of all projects".into()),
        ),
        Err(error) if error == DEADLINE => Err(error),
        Err(error) => Ok(Some(error)),
    }
}

/// What the Keeper answered about ended attempts, not yet judged under a policy.
pub(super) struct Answer {
    rows: Result<Value, String>,
    unknown: Option<String>,
}

impl Answer {
    /// The history of `host` as `policy` counts it at `now`.
    pub(super) fn judged(&self, host: &str, policy: &Policy, now: i64) -> Fleet {
        let mut fleet = match &self.rows {
            Ok(rows) => reduce(rows, host, policy, now),
            Err(error) => unavailable(error.clone()),
        };
        fleet.history_unknown = self.unknown.clone();
        fleet.total_unknown = self.unknown.clone().or(fleet.total_unknown);
        fleet
    }
}

/// Let the tick report its deadline while retaining other failures as unavailable history.
/// `complete` asks also whether the rows are the whole history.
pub(super) fn fetch(
    keeper: &dyn Transport,
    end: Option<Instant>,
    complete: bool,
) -> Result<Answer, String> {
    let unknown = match complete {
        true => history_unknown(keeper, end)?,
        false => None,
    };
    // The Keeper selects by start time, so the window reaches past the longest running attempt.
    let rows = match ask(keeper, "attempts?fmt=json&since=7d", end) {
        Err(error) if error == DEADLINE => return Err(error),
        rows => rows,
    };
    Ok(Answer { rows, unknown })
}

/// One read judged at once.
pub(super) fn read(
    keeper: &dyn Transport,
    host: &str,
    policy: &Policy,
    now: i64,
    end: Option<Instant>,
    complete: bool,
) -> Result<Fleet, String> {
    Ok(fetch(keeper, end, complete)?.judged(host, policy, now))
}

/// Keep local health history and per-family failure counts across writer hosts.
fn reduce(rows: &Value, host: &str, policy: &Policy, now: i64) -> Fleet {
    let Some(rows) = rows.as_array() else {
        return unavailable("keeper attempts response must be an array".into());
    };
    let stamp = |value: &Value| chrono::DateTime::parse_from_rfc3339(value.as_str()?).ok();
    let mut recent: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            if row["role"] != "implement" {
                return None;
            }
            let attempt_host = row["host"].as_str()?;
            let started = stamp(&row["started_at"])?;
            let ended = stamp(&row["ended_at"])?;
            let class = row["exit_class"]
                .as_str()
                .filter(|class| !class.is_empty())?;
            (started <= ended && (now.saturating_sub(86_400)..=now).contains(&ended.timestamp()))
                .then_some((ended, started, class, attempt_host, row["item"].as_str()))
        })
        .collect();
    recent.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let local = recent.iter().filter(|row| same_host(row.3, host, policy));
    let mut families: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let window = policy
        .barren_window_runs
        .max(policy.barren_family_pause_runs)
        .min(50);
    for (_, _, class, _, item) in &recent {
        let Some(item) = item.filter(|key| key.contains(':')) else {
            continue;
        };
        let (seen, barren) = families.entry(family(item)).or_default();
        if *seen < window {
            *seen += 1;
            *barren += usize::from(*class != "ok");
        }
    }
    // No upper bound: an attempt can end after `now` was read and before the Keeper answered.
    let counted = || {
        rows.iter().filter(|row| {
            stamp(&row["ended_at"]).is_some_and(|at| at.timestamp() >= now.saturating_sub(3599))
        })
    };
    // An ended attempt without both counters used an unknown number of tokens.
    let unreported = |row: &&Value| !row["tokens_in"].is_u64() || !row["tokens_out"].is_u64();
    let total_unknown = counted()
        .any(|row| unreported(&row))
        .then(|| "an ended attempt reports no token count".into());
    let tokens_last_hour = counted()
        .map(|row| {
            let count = |name: &str| row[name].as_u64().unwrap_or(0);
            count("tokens_in").saturating_add(count("tokens_out"))
        })
        .fold(0, u64::saturating_add);
    // Only an attempt whose own usage is counted here replaces the estimate of its start.
    let reported_runs = counted()
        .filter(|row| !unreported(row))
        .filter_map(|row| row["attempt_id"].as_str().map(str::to_owned))
        .collect();
    Fleet {
        known: true,
        error: None,
        tokens_last_hour,
        total_unknown,
        history_unknown: None,
        reported_runs,
        host_ok_24h: local.clone().filter(|row| row.2 == "ok").count(),
        host_recent: local
            .take(policy.barren_window_runs.min(50))
            .map(|row| row.2.to_owned())
            .collect(),
        barren_families: families
            .into_iter()
            .filter(|(_, (_, barren))| *barren >= policy.barren_family_pause_runs)
            .map(|(family, (_, barren))| (family, barren))
            .collect(),
    }
}

/// Filter paused families before the seed or any batch member can be claimed.
pub(super) fn skip_barren(ready: &mut Value, fleet: &Fleet) -> Vec<Value> {
    let mut skipped = Vec::new();
    if let Some(items) = ready["items"].as_array_mut() {
        items.retain(|item| {
            let Some(key) = item["key"].as_str() else {
                return true;
            };
            let name = family(key);
            let Some(count) = fleet.barren_families.get(&name) else {
                return true;
            };
            skipped.push(json!({"item_key":key,"reason":format!("barren_family:{name}:{count}")}));
            false
        });
    }
    skipped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feeder::{refusals, HostFacts};
    use serde_json::json;

    const HOST: &str = "alder.build.example";
    const ALIAS: &str = "alder-worker";

    /// Three failed attempts across hosts pause just that family before batching.
    #[test]
    fn barren_family_is_skipped_across_hosts() {
        let policy = Policy::default();
        let start = "2027-01-01T00:00:00Z";
        let end = "2027-01-01T00:01:00Z";
        let now = chrono::DateTime::parse_from_rfc3339(end)
            .unwrap()
            .timestamp();
        let row = |host, item, role, exit_class| {
            json!({"host":host,"item":item,"role":role,"started_at":start,
                   "ended_at":end,"exit_class":exit_class})
        };
        let fleet = reduce(
            &json!([
                row("fixture-a", "demo:ALPHA-1", "implement", "timeout"),
                row("fixture-b", "demo:ALPHA-2", "implement", "worker_crash"),
                row("fixture-c", "demo:ALPHA-3", "implement", "timeout"),
                row("fixture-c", "demo:BETA-1", "implement", "timeout"),
                row("fixture-c", "demo:BETA-2", "review", "timeout"),
            ]),
            "fixture-a",
            &policy,
            now,
        );
        let mut ready = json!({"items":[{"key":"demo:ALPHA-4"},{"key":"demo:BETA-3"}]});
        assert_eq!(
            skip_barren(&mut ready, &fleet),
            [json!({"item_key":"demo:ALPHA-4","reason":"barren_family:DEMO:ALPHA:3"})]
        );
        assert_eq!(ready["items"], json!([{"key":"demo:BETA-3"}]));
        assert_eq!(fleet.host_recent, ["timeout"]);
    }

    #[test]
    fn host_attempts_reduce_to_recent_classes_and_ok_count() {
        let mut p = Policy::default();
        p.host_aliases.insert(ALIAS.into(), HOST.into());
        p.barren_window_runs = 2;
        let now = 1_800_000_000;
        let at = |age| {
            chrono::DateTime::from_timestamp(now - age, 0)
                .unwrap()
                .to_rfc3339()
        };
        let row = |host, role, started_at, ended_at, exit_class| {
            json!({"host":host,"role":role,"started_at":started_at,
                   "ended_at":ended_at,"exit_class":exit_class})
        };
        let rows = json!([
            row(HOST, "implement", at(400), Some(at(301)), "ok"),
            row(ALIAS, "implement", at(300), Some(at(200)), "worker_crash"),
            row(HOST, "implement", at(200), Some(at(100)), "timeout"),
            row(HOST, "implement", at(100), None, "ok"),
            row(
                "birch.build.example",
                "implement",
                at(100),
                Some(at(90)),
                "ok"
            ),
            row(HOST, "review", at(100), Some(at(80)), "ok"),
            row(HOST, "implement", at(90_001), Some(at(90_000)), "ok"),
            row(HOST, "implement", at(50), Some(at(-1)), "ok")
        ]);
        let fleet = reduce(&rows, HOST, &p, now);
        assert_eq!(fleet.host_recent, ["timeout", "worker_crash"]);
        assert_eq!(fleet.host_ok_24h, 1);
    }

    fn policy() -> Policy {
        Policy {
            max_writers: [(HOST.into(), 5)].into(),
            ..Policy::default()
        }
    }

    fn facts(fleet: Fleet) -> HostFacts {
        let mut f: HostFacts = serde_json::from_value(json!({
            "host":HOST,"free_ram_bytes":8000000000u64,"free_disk_bytes":20000000000u64,
            "observed_at":1000,"now":1000,"quota_remaining_percent":80
        }))
        .unwrap();
        f.fleet = fleet;
        f
    }

    #[test]
    fn barren_rate_refusals_follow_the_host_history() {
        let mut f = facts(Fleet {
            known: true,
            host_recent: ["ok", "timeout", "timeout", "worker_crash", "ok", "timeout"]
                .map(str::to_owned)
                .to_vec(),
            host_ok_24h: 2,
            ..Fleet::default()
        });
        assert_eq!(refusals(&f, &policy(), None), ["barren_rate:4/6"]);
        f.fleet.host_recent[1] = "ok".into();
        assert!(refusals(&f, &policy(), None).is_empty());
    }

    #[test]
    fn an_unreadable_attempt_list_refuses_admission() {
        struct Offline;
        impl Transport for Offline {
            fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
                assert_eq!(verb, "attempts?fmt=json&since=7d");
                assert!(body.is_none());
                Err("offline".into())
            }
        }
        let p = policy();
        let fleet = read(&Offline, HOST, &p, 1000, None, false).unwrap();
        assert_eq!(refusals(&facts(fleet), &p, None), ["attempts_unavailable"]);
    }
    /// A host with no recent success waits for its first writer before admitting another.
    #[test]
    fn canary_waits_for_a_successful_writer_before_fanout() {
        let mut facts = facts(Fleet {
            known: true,
            ..Fleet::default()
        });
        let policy = policy();
        assert!(refusals(&facts, &policy, None).is_empty());
        facts.running_writers = 1;
        assert_eq!(refusals(&facts, &policy, None), ["canary_in_progress"]);
        facts.fleet.host_ok_24h = 1;
        assert!(refusals(&facts, &policy, None).is_empty());
    }
}

/// Tokens of attempts of every role that ended within the hour count against the budget.
#[cfg(test)]
#[test]
fn the_tokens_of_the_last_hour_are_summed_and_refused_at_the_budget() {
    let now = 1_800_000_000;
    let ended = |age| {
        chrono::DateTime::from_timestamp(now - age, 0)
            .unwrap()
            .to_rfc3339()
    };
    let rows = json!([
        {"role":"implement","ended_at":ended(10),"tokens_in":600,"tokens_out":100},
        {"role":"review","ended_at":ended(3599),"tokens_in":300,"tokens_out":0},
        {"role":"implement","ended_at":ended(3600),"tokens_in":5000,"tokens_out":5000},
        {"role":"implement","ended_at":null,"tokens_in":5000,"tokens_out":5000},
    ]);
    let policy = Policy {
        token_budget_per_hour: Some(1000),
        ..Policy::default()
    };
    let mut facts: super::HostFacts = serde_json::from_value(json!({
        "host":"fixture","free_ram_bytes":8_000_000_000u64,"free_disk_bytes":20_000_000_000u64,
        "observed_at":now,"now":now
    }))
    .unwrap();
    facts.fleet = reduce(&rows, "fixture", &policy, now);
    assert_eq!(facts.fleet.tokens_last_hour, 1000);
    assert!(super::refusals(&facts, &policy, None).contains(&"token_budget:1000/1000".to_owned()));
    // An attempt that ended after the tick read its clock counts; an old one keeps its estimate.
    let rows = json!([
        {"attempt_id":"late","ended_at":ended(-5),"tokens_in":700,"tokens_out":0},
        {"attempt_id":"old","ended_at":ended(3600),"tokens_in":900,"tokens_out":0},
    ]);
    let fleet = reduce(&rows, "fixture", &policy, now);
    assert_eq!(fleet.tokens_last_hour, 700);
    assert_eq!(fleet.reported_runs, ["late".to_owned()].into());
    assert_eq!(fleet.total_unknown, None);
    // An attempt that ended without both counters leaves the total unknown and its estimate booked.
    for usage in [json!({"tokens_in":5}), json!({"tokens_out":5}), json!({})] {
        let mut row = json!({"attempt_id":"part","ended_at":ended(10)});
        row.as_object_mut()
            .unwrap()
            .extend(usage.as_object().unwrap().clone());
        facts.fleet = reduce(&json!([row]), "fixture", &policy, now);
        assert!(facts.fleet.reported_runs.is_empty(), "{usage}");
        let refusals = super::refusals(&facts, &policy, None);
        assert!(
            refusals
                .iter()
                .any(|r| r.starts_with("token_total_unknown")),
            "{usage}: {refusals:?}"
        );
    }
}
