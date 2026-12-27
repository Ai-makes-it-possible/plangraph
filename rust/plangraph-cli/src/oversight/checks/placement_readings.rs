use super::{operational::sources::spawn_state, Context, Observation, Severity, Signal};
use pg_worker_core::{admission::live::Sweep, run::record_file::read_json};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, BufRead, BufReader},
    path::Path,
};

pub(super) const ID: &str = "placement.readings";
const MAX_SWEEP_AGE: i64 = 600;
const DAY: i64 = 86400;

/// Report the sweep's coverage and the placement decisions that dispatched in the last day.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let placement = spawn_state(ctx, None).join("placement");
    let sweep = read_json(&placement.join("readings.json"))
        .ok()
        .and_then(|value| serde_json::from_value(value).ok());
    let (decisions, blind) = recent_decisions(&placement.join("decisions.jsonl"), ctx.now);
    Ok(judge(ctx.now, sweep.as_ref(), &decisions, blind))
}

/// Retain the last 24 hours and keep valid rows when one row is unreadable.
fn recent_decisions(path: &Path, now: i64) -> (Vec<Value>, Option<String>) {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return (Vec::new(), None),
        Err(_) => return (Vec::new(), Some("cannot read placement decisions".into())),
    };
    let mut gaps = 0;
    let mut rows = Vec::new();
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else {
            gaps += 1;
            break;
        };
        let row: Option<Value> = serde_json::from_str(&line).ok();
        let Some((at, row)) = row.and_then(|row| Some((row["now"].as_i64()?, row))) else {
            gaps += 1;
            continue;
        };
        if (0..=DAY).contains(&now.saturating_sub(at)) {
            rows.push(row);
        }
    }
    (
        rows,
        (gaps > 0).then(|| format!("{gaps} unreadable placement decision rows")),
    )
}

/// Interpret sweep ages and keep the numbers for each host's successful reservations.
fn judge(
    now: i64,
    sweep: Option<&Sweep>,
    decisions: &[Value],
    blind: Option<String>,
) -> Observation {
    let mut signals = Vec::new();
    let age = sweep.and_then(|s| now.checked_sub(i64::try_from(s.swept_at).ok()?));
    if age.is_none_or(|age| !(0..=MAX_SWEEP_AGE).contains(&age)) {
        let message = age.map_or_else(
            || "placement readings are missing or unreadable".into(),
            |age| format!("placement readings age is {age} s, expected 0 through 600 s"),
        );
        signals.push(Signal::new("sweep", Severity::Urgent, &message));
    }
    for (id, host) in sweep.into_iter().flat_map(|sweep| &sweep.hosts) {
        if host.unknown_sweeps >= 3 {
            let mut signal = Signal::new(
                id,
                Severity::Urgent,
                &format!(
                    "{id} has unknown placement readings in {} consecutive sweeps",
                    host.unknown_sweeps
                ),
            );
            signal.evidence = json!(host);
            signals.push(signal);
        }
    }
    let mut seen = BTreeSet::new();
    let mut incomplete = 0_u64;
    let mut failed = 0_u64;
    let mut starts = BTreeMap::<&str, Vec<Value>>::new();
    for row in decisions {
        let decision = &row["decision"];
        if row["alarm"] == "placement_unavailable" {
            failed += 1;
        }
        let Some(id) = row["run_id"].as_str() else {
            continue;
        };
        let Some(host) = decision["host"].as_str() else {
            continue;
        };
        if row["target_recheck"] == true {
            continue;
        }
        if !seen.insert(id) {
            continue;
        }
        let candidates = row["measured_hosts"]
            .as_u64()
            .or_else(|| {
                decision["inputs"]
                    .as_object()
                    .map(|inputs| inputs.len() as u64)
            })
            .unwrap_or(0);
        if row["eligible_hosts"]
            .as_u64()
            .or_else(|| {
                decision["inputs"]
                    .as_object()
                    .map(|inputs| inputs.len() as u64)
            })
            .is_some_and(|eligible| eligible > candidates)
        {
            incomplete += 1;
        }
        starts.entry(host).or_default().push(json!({
            "run_id": id, "at": row["now"], "class": row["class"], "inputs": decision["inputs"][host],
        }));
    }
    if incomplete > 0 {
        let mut signal = Signal::new(
            "coverage",
            Severity::Warn,
            &format!("{incomplete} placement starts in the last 24 hours lacked readings for eligible candidates"),
        );
        signal.window_count = Some(incomplete);
        signals.push(signal);
    }
    if failed > 0 {
        let mut signal = Signal::new(
            "decision-failure",
            Severity::Warn,
            &format!("{failed} placement commands failed in the last 24 hours"),
        );
        signal.window_count = Some(failed);
        signals.push(signal);
    }
    let data = starts
        .into_iter()
        .map(|(host, rows)| (host, json!({"count":rows.len(),"starts":rows})))
        .collect::<BTreeMap<_, _>>();
    Observation {
        signals,
        data: json!({"sweep_age_s":age, "starts_by_host":data}),
        complete: blind.is_none(),
        blind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stale sweep is critical at 601 seconds and healthy at 600.
    #[test]
    fn placement_readings_critical_at_601_seconds() {
        let sweep = Sweep {
            swept_at: 1000,
            hosts: BTreeMap::new(),
        };
        assert!(judge(1600, Some(&sweep), &[], None).signals.is_empty());
        let observed = judge(1601, Some(&sweep), &[], None);
        assert_eq!(observed.signals[0].severity, Severity::Urgent);
        assert!(observed.signals[0].summary.contains("601 s"));
    }

    /// Unknown streaks and incomplete start coverage have independent severity and evidence.
    #[test]
    fn placement_readings_reports_unknown_streak_and_start_numbers() {
        let sweep: Sweep = serde_json::from_value(json!({
            "swept_at":1000,"hosts":{
                "blind":{"received_at_ms":null,"unknown_sweeps":3,"error":"unknown: host unreachable"},
                "passing":{"received_at_ms":1000000,"unknown_sweeps":0,"error":null}
            }
        })).unwrap();
        let start = json!({"now":1000,"run_id":"run-fixture","class":"reviewer","eligible_hosts":2,"measured_hosts":1,
            "decision":{"host":"passing","inputs":{"passing":"mem_available_mb=1234"}}});
        let observed = judge(1001, Some(&sweep), &[start.clone(), start], None);
        assert_eq!(observed.signals[0].severity, Severity::Urgent);
        assert_eq!(observed.signals[0].subject, "blind");
        assert_eq!(observed.signals[1].severity, Severity::Warn);
        let host = &observed.data["starts_by_host"]["passing"];
        assert_eq!(host["count"], 1);
        assert_eq!(host["starts"][0]["inputs"], "mem_available_mb=1234");
    }

    /// An intentionally pinned start has complete coverage with just its selected candidate.
    #[test]
    fn pinned_readings_are_complete_without_the_rest_of_the_registry() {
        let sweep = Sweep {
            swept_at: 1000,
            hosts: BTreeMap::new(),
        };
        let start = json!({"now":1000,"run_id":"run-pinned","registry_hosts":9,
            "eligible_hosts":1,"measured_hosts":1,"decision":{"host":"worker"}});
        assert!(judge(1001, Some(&sweep), &[start], None).signals.is_empty());
    }
}
