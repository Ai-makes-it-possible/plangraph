use super::{friction, operational::sources, Context, Observation, Severity, Signal};
use crate::ci_watch::keeper::{self, SliceKeeper};
use crate::feeder::{SlowKeeper, Transport};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub(in crate::oversight) const ID: &str = "runs.failure-reasons";
const DAY: i64 = 86_400;
const THRESHOLD: u64 = 3;
const GOAL_ID: &str = "RUN-FAILURE-TRACKING";
const GOAL: &str = "plangraph:RUN-FAILURE-TRACKING";

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Daily {
    day: String,
    reason: String,
    hosts: BTreeMap<String, u64>,
}

#[derive(Debug)]
struct Delivery {
    key: String,
    definition: Option<Value>,
    note: String,
}

impl Daily {
    /// Use a stable identifier for the same normalized reason across runs.
    fn identity(&self) -> String {
        let sha = format!("{:x}", Sha256::digest(self.reason.as_bytes()));
        sha[..16].to_owned()
    }

    /// Use the same marker to resume incomplete delivery and to detect prior incidents.
    fn marker(&self) -> String {
        format!("Run failure {} {}:", self.day, self.identity())
    }

    /// Count each run once across the recorded hosts.
    fn total(&self) -> u64 {
        self.hosts.values().sum()
    }

    /// Render the total and per-host observations for the attended inbox.
    fn signal(&self) -> Signal {
        let hosts = self
            .hosts
            .iter()
            .map(|(host, count)| format!("{host}={count}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut signal = Signal::new(
            &format!("{}:{}", self.day, self.identity()),
            Severity::Info,
            &format!(
                "RUN-FAILURES {} {}: {} ({hosts})",
                self.day,
                self.reason,
                self.total()
            ),
        );
        signal.window_count = Some(self.total());
        signal.evidence = json!({"day":self.day, "reason":self.reason, "hosts":self.hosts});
        signal
    }
}

/// Retain two UTC dates so a failure just before midnight gets another poll.
fn daily(rows: &[Value], now: i64, host: &str) -> (Vec<Daily>, usize) {
    let first_day = now.div_euclid(DAY) - 1;
    let mut unique = BTreeMap::new();
    let mut invalid = 0;
    for row in rows {
        match friction::failed_run(row) {
            Some(true) => (),
            Some(false) => continue,
            None => {
                invalid += 1;
                continue;
            }
        }
        let Some(id) = row["run_id"].as_str().filter(|id| !id.trim().is_empty()) else {
            invalid += 1;
            continue;
        };
        let Some(ended) = row["ended"]
            .as_f64()
            .filter(|at| at.is_finite() && *at > 0.0 && *at <= now as f64)
        else {
            invalid += 1;
            continue;
        };
        let ended = ended as i64;
        if ended.div_euclid(DAY) < first_day {
            continue;
        }
        let observed_host = row["host"]
            .as_str()
            .filter(|host| super::super::config::valid_id(host) && host.len() <= 64)
            .unwrap_or(host);
        let raw = friction::recorded_reason(row).unwrap_or("unspecified failure");
        let observation = (ended, observed_host, reason(raw));
        let prior = unique.entry(id).or_insert_with(|| observation.clone());
        if observation.0 > prior.0 {
            *prior = observation;
        }
    }
    let mut groups = BTreeMap::<_, BTreeMap<String, u64>>::new();
    for (ended, host, reason) in unique.into_values() {
        let Some(date) = chrono::DateTime::from_timestamp(ended, 0) else {
            continue;
        };
        let by_host = groups.entry((date.date_naive(), reason)).or_default();
        *by_host.entry(host.to_owned()).or_default() += 1;
    }
    let daily = groups
        .into_iter()
        .map(|((date, reason), hosts)| Daily {
            day: date.to_string(),
            reason,
            hosts,
        })
        .collect();
    (daily, invalid)
}

/// A structured reason code stays stable when its diagnostic detail changes.
fn reason(raw: &str) -> String {
    let head = raw
        .split_once(':')
        .map(|(head, _)| head.trim())
        .filter(|head| {
            head.contains('_') && head.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        });
    friction::signature(head.unwrap_or(raw))
}

/// Match declarations in descriptions and notes using the same normalization as counts.
fn tracks(item: &Value, name: &str) -> bool {
    ["description", "note"]
        .into_iter()
        .filter_map(|field| item[field].as_str())
        .flat_map(str::lines)
        .filter_map(|line| line.trim().strip_prefix(friction::MARKER))
        .any(|declared| reason(declared) == name)
}

/// Select a live fix and decide whether this observation requires a Keeper write.
fn plan(daily: &Daily, items: &[Value]) -> Option<Delivery> {
    let marker = daily.marker();
    if items
        .iter()
        .flat_map(|item| item["incidents"].as_array().into_iter().flatten())
        .any(|incident| {
            incident["text"]
                .as_str()
                .and_then(|text| text.lines().next())
                == Some(marker.as_str())
        })
    {
        return None;
    }
    let existing = items
        .iter()
        .filter(|item| !matches!(item["state"].as_str(), Some("done" | "cancelled")))
        .filter(|item| tracks(item, &daily.reason))
        .filter_map(|item| Some((item["key"].as_str()?, item)))
        .filter(|(key, _)| key.starts_with("plangraph:"))
        .min_by_key(|(key, _)| *key);
    let total = daily.total();
    let unit = if total == 1 { "run" } else { "runs" };
    let note = format!(
        "{marker}\n{total} {unit} for {} on {} UTC.",
        daily.reason, daily.day
    );
    if let Some((key, item)) = existing {
        let pending_first_incident = item["description"]
            .as_str()
            .is_some_and(|description| description.lines().any(|line| line == marker));
        return (total >= THRESHOLD || pending_first_incident).then(|| Delivery {
            key: key.to_owned(),
            definition: None,
            note,
        });
    }
    let id = format!(
        "RUN-FAILURE-{}-{}",
        daily.identity().to_ascii_uppercase(),
        daily.day
    );
    let key = format!("plangraph:{id}");
    if items.iter().any(|item| item["key"] == key) {
        return None;
    }
    let definition = json!({
        "project": "plangraph", "id": id, "kind": "lane", "under": GOAL,
        "title": format!("Fix run failure {}", daily.reason),
        "description": format!(
            "Why: The daily run record tally found this failure reason.\nHow: Diagnose the recorded failure and add a regression test for its cause.\n{}{}\n{marker}",
            friction::MARKER, daily.reason
        ),
        "done_criteria": "The failure has a verified cause and an affected regression test passes."
    });
    Some(Delivery {
        key,
        definition: Some(definition),
        note,
    })
}

/// Create the standing goal through the same Keeper definition path as its lanes.
fn ensure_goal(keeper: &mut impl SliceKeeper) -> Result<(), String> {
    match keeper.show(GOAL)? {
        None => keeper.create_items(vec![json!({
            "project":"plangraph", "id":GOAL_ID, "kind":"goal", "operator":false,
            "title":"Track terminal run failures",
            "description":"Why: Recurring runner failures need fix lanes.\nHow: Attach observed failures and their daily incidents to this goal.",
            "done_criteria":"Covered daily run failures reach their Keeper fix lanes."
        })]),
        Some(goal) if goal["kind"] == "goal" && goal["state"].as_str().is_some_and(|state| !matches!(state, "done" | "cancelled")) => Ok(()),
        Some(_) => Err(format!("Keeper parent {GOAL} must be an active goal")),
    }
}

/// Serialize delivery so a retry reads the Keeper's incident history before writing.
fn deliver(ctx: &Context<'_>, daily: &[Daily]) -> Result<(), String> {
    let path = ctx
        .home
        .join(".local/state/plangraph/oversight/run-failure-delivery");
    let _lock =
        crate::atomic::try_lock(&path).map_err(|e| format!("run failure delivery lock: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut keeper = keeper::http(ctx.env)?;
    let mut snapshot = SlowKeeper {
        env: ctx.env,
        max_time_secs: 10,
    }
    .call(
        "snapshot?fmt=json&fields=state,description,note,incidents&blocks=items",
        None,
    )?;
    let items = snapshot["items"]
        .as_array_mut()
        .ok_or("keeper snapshot missing items")?;
    let mut failed = BTreeMap::new();
    let mut goal = None;
    for row in daily {
        if failed.contains_key(&row.reason) {
            continue;
        }
        let Some(delivery) = plan(row, items) else {
            continue;
        };
        if Instant::now() >= deadline {
            return Err("run failure delivery exhausted its hourly check budget".into());
        }
        if let Some(mut definition) = delivery.definition {
            if let Err(error) = goal.get_or_insert_with(|| ensure_goal(&mut keeper)) {
                failed.insert(&row.reason, format!("{}: {error}", delivery.key));
                continue;
            }
            if let Err(error) = keeper.create_items(vec![definition.clone()]) {
                failed.insert(&row.reason, format!("{}: {error}", delivery.key));
                continue;
            }
            definition["key"] = json!(delivery.key);
            definition["state"] = json!("open");
            items.push(definition);
        }
        if let Err(error) = keeper.incident(&delivery.key, &delivery.note) {
            failed.insert(&row.reason, format!("{}: {error}", delivery.key));
            continue;
        }
        if let Some(item) = items.iter_mut().find(|item| item["key"] == delivery.key) {
            let entry = json!({"text":delivery.note});
            match &mut item["incidents"] {
                Value::Array(incidents) => incidents.push(entry),
                other => *other = json!([entry]),
            }
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed.into_values().collect::<Vec<_>>().join(" | "))
    }
}

/// Publish daily counts even when Keeper delivery is temporarily unavailable.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let (rows, coverage) = sources::runs(ctx)?;
    let (daily, malformed) = daily(&rows, ctx.now, ctx.host);
    let delivery = if daily.is_empty() {
        None
    } else {
        deliver(ctx, &daily).err()
    };
    let invalid = (malformed > 0)
        .then(|| format!("{malformed} native run records have invalid failure facts"));
    let gaps = coverage
        .into_iter()
        .chain(invalid)
        .chain(delivery)
        .collect::<Vec<_>>();
    Ok(Observation {
        signals: daily.iter().map(Daily::signal).collect(),
        data: json!(daily),
        complete: gaps.is_empty(),
        blind: (!gaps.is_empty()).then(|| gaps.join(" | ")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Duplicate records do not change host counts or the threshold, and a
    /// reason's first sighting opens its own fix lane.
    #[test]
    fn utc_counts_reuse_the_existing_item_and_open_a_new_reason() {
        let row = |id: &str, host: &str, reason: &str, at: u64| json!({"run_id": id, "host": host, "reason": reason, "ended": at, "status": "failed"});
        let repeated = row("run-a", "runner-a", "no_commit: no work", 86_408);
        let (data, invalid) = daily(
            &[
                repeated.clone(),
                repeated,
                row("run-b", "runner-a", "no_commit: empty result", 86_410),
                row("run-c", "runner-b", "no_commit", 86_411),
                row("run-d", "runner-a", "new_failure", 86_412),
                row("run-e", "runner-b", "no_commit", 86_399),
                row("run-f", "runner-b", "future_failure", 86_421),
            ],
            86_420,
            "fixture",
        );
        assert_eq!(invalid, 1);
        assert_eq!(data.len(), 3);
        let existing = json!({
            "key": "plangraph:FIX-NO-COMMIT", "state": "open",
            "description": "Friction-Signature: no_commit",
        });
        let old = &data[0];
        assert_eq!(old.day, "1970-01-01");
        assert!(plan(old, std::slice::from_ref(&existing)).is_none());
        let known = &data[2];
        assert_eq!(known.day, "1970-01-02");
        assert_eq!(known.reason, "no_commit");
        assert_eq!(
            known.hosts,
            BTreeMap::from([("runner-a".into(), 2), ("runner-b".into(), 1)])
        );
        assert!(known.signal().summary.contains("runner-a=2, runner-b=1"));
        let incident = plan(known, std::slice::from_ref(&existing)).unwrap();
        assert_eq!(incident.key, "plangraph:FIX-NO-COMMIT");
        assert!(incident.definition.is_none());
        assert!(incident.note.contains("3 runs"));

        let mut delivered = existing;
        delivered["incidents"] = json!([{"text": incident.note}]);
        assert!(plan(known, &[delivered]).is_none());
        let new = plan(&data[1], &[]).unwrap();
        let mut definition = new.definition.unwrap();
        assert_eq!(definition["under"], "plangraph:RUN-FAILURE-TRACKING");
        assert_eq!(
            new.key,
            format!("plangraph:{}", definition["id"].as_str().unwrap())
        );
        assert!(new.note.contains("1 run"));
        definition["key"] = json!(new.key);
        definition["state"] = json!("open");
        let retry = plan(&data[1], &[definition]).unwrap();
        assert_eq!(retry.note, new.note);
        assert!(retry.definition.is_none());
    }

    #[test]
    fn missing_inventory_and_malformed_terminal_facts_leave_coverage_gaps() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("runs");
        assert!(sources::read_runs(&root).is_err());
        std::fs::create_dir(&root).unwrap();
        assert_eq!(sources::read_runs(&root).unwrap(), (vec![], None));
        let rows = [
            json!({"status":"failed", "ended":90}),
            json!({"status":"failed", "run_id":"", "ended":90}),
            json!({"status":"refused", "run_id":"missing-time"}),
            json!({"status":"timeout", "run_id":"bad-time", "ended":0}),
            json!({"status":"timeout", "run_id":"future", "ended":101}),
            json!({"status":"running", "run_id":"in-progress"}),
            json!({"status":"failed", "run_id":"valid", "ended":100}),
        ];
        let (observed, gaps) = daily(&rows, 100, "fixture");
        assert_eq!(gaps, 5);
        assert_eq!(observed[0].total(), 1);
    }

    #[test]
    fn standing_goal_is_created_once_and_terminal_goal_refuses() {
        #[derive(Default)]
        struct Keeper(Option<Value>);

        impl SliceKeeper for Keeper {
            fn show(&mut self, key: &str) -> Result<Option<Value>, String> {
                assert_eq!(key, GOAL);
                Ok(self.0.clone())
            }

            fn create_items(&mut self, mut items: Vec<Value>) -> Result<(), String> {
                assert!(self.0.is_none());
                assert_eq!(items.len(), 1);
                let mut item = items.pop().unwrap();
                assert_eq!(item["id"], GOAL_ID);
                assert_eq!(item["kind"], "goal");
                item["state"] = json!("open");
                self.0 = Some(item);
                Ok(())
            }

            fn edit_definition(&mut self, _: &str, _: Value) -> Result<(), String> {
                panic!("the goal should never be edited")
            }
        }

        let mut keeper = Keeper::default();
        ensure_goal(&mut keeper).unwrap();
        ensure_goal(&mut keeper).unwrap();
        keeper.0.as_mut().unwrap()["state"] = json!("done");
        assert!(ensure_goal(&mut keeper)
            .unwrap_err()
            .contains("active goal"));
    }
}
