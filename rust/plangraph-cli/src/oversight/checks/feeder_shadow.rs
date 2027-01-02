//! Compare the local feeder's last 30 minutes of shadow batches with real writer runs.
use super::{Context, Observation};
use crate::deploy_manifest::Scope;
use crate::feeder::shadow::{item_keys, Outcome, Shadow, WINDOW_SECONDS};
use crate::feeder::start_record::{PERMITTED, RECORD};
use crate::feeder::{host_id, KnownNames};
use crate::oversight::finding::{Severity, Signal};
use pg_worker_core::run::chain_record_pick::booking::{report_run, status_matches};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;

pub(in crate::oversight) const ID: &str = "feeder.shadow";

const LIVE_FEEDER: &str = "live-feeder";
const NO_RECORD: &str = "no-record";
/// The unit fires every two minutes; this long without a record means it writes none.
const RECORD_STALE_SECONDS: i64 = 600;

/// The findings this pass observed well enough to clear, whatever else it could not read.
pub(in crate::oversight) fn known_absences(data: &Value) -> Vec<&'static str> {
    let compared = data["comparison_complete"] == true;
    [
        (data["live_inventory_complete"] == true, LIVE_FEEDER),
        (data["unit_records"] == true, NO_RECORD),
        (compared, "disagreement"),
        (data.get("coverage_gap") == Some(&Value::Null), "coverage"),
    ]
    .into_iter()
    .filter_map(|(known, subject)| known.then_some(subject))
    .collect()
}

/// The status files of the writers this computer was permitted to start: the start record and
/// the permissions kept from rows that aged out of it.
fn permitted_starts(probe: &dyn super::Probe, home: &Path) -> Result<BTreeSet<String>, String> {
    let state = home.join(".local/state/plangraph/feeder");
    // The record first: a row that leaves it meanwhile was kept before it left.
    let text = probe.read_file(&state.join(RECORD))?.unwrap_or_default();
    let kept = probe.read_file(&state.join(PERMITTED))?.unwrap_or_default();
    let rows: Vec<Value> = String::from_utf8_lossy(&text)
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()
        .map_err(|_| "invalid feeder start record")?;
    Ok(rows
        .iter()
        .filter(|row| row["event"] == "start")
        .filter_map(|row| {
            let path = row["status_path"].as_str()?;
            status_matches(Path::new(path), row["run_id"].as_str()).then_some(path)
        })
        .chain(String::from_utf8_lossy(&kept).lines())
        .map(str::to_owned)
        .collect())
}

/// Whether the feeder unit records: true with a fresh record or a timer that is not running,
/// false for a timer that has run long enough without one, `None` when neither is shown.
fn unit_records(ctx: &Context<'_>, samples: &[Shadow]) -> Option<bool> {
    let fresh = ctx.now.saturating_sub(RECORD_STALE_SECONDS)..=ctx.now;
    if samples.iter().any(|row| fresh.contains(&row.at)) {
        return Some(true);
    }
    let fields = "--property=ActiveState,ActiveEnterTimestamp";
    let args = ["show", "pg-feeder.timer", fields];
    let shown = super::units::systemctl(ctx.probe, Scope::User, &args).ok()?;
    let timer = super::units::properties(&shown).ok()?;
    match timer.get("ActiveState")?.as_str() {
        "inactive" | "failed" => Some(true),
        // A timer that has only just started has not had the time to write.
        "active" => {
            let since = super::units::trigger(timer.get("ActiveEnterTimestamp")?).ok()??;
            (ctx.now.saturating_sub(since) >= RECORD_STALE_SECONDS).then_some(false)
        }
        _ => None,
    }
}

/// Read the atomically published sample window if this host runs a shadow.
pub(super) fn read(probe: &dyn super::Probe, home: &Path) -> Result<Option<Vec<Shadow>>, String> {
    let path = home.join(".local/state/plangraph/feeder/shadow.json");
    probe
        .read_file(&path)?
        .map(|bytes| {
            serde_json::from_slice(&bytes).map_err(|_| "invalid feeder shadow history".into())
        })
        .transpose()
}

/// Read shadow history and the native records used by the writer health checks.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let history = read(ctx.probe, ctx.home);
    // A history that cannot be read says nothing about how old its last record is.
    let unread = history.is_err();
    let (samples, sample_error) = match history {
        Ok(Some(rows)) => (rows, None),
        Ok(None) => (Vec::new(), Some("feeder shadow history missing".into())),
        Err(error) => (Vec::new(), Some(error)),
    };
    let (runs, run_error) = match super::operational::sources::runs(ctx) {
        Ok((runs, coverage)) => (runs, coverage),
        Err(error) => (Vec::new(), Some(error)),
    };
    let (permitted, record_error) = match permitted_starts(ctx.probe, ctx.home) {
        Ok(permitted) => (permitted, None),
        Err(error) => (BTreeSet::new(), Some(error)),
    };
    let registry = ctx.known_names();
    let mut data = comparison(
        &samples,
        &runs,
        &permitted,
        registry.as_ref().unwrap_or(&KnownNames::new()),
        ctx.host,
        ctx.now,
    );
    let records = unit_records(ctx, &samples).filter(|recording| *recording || !unread);
    let has_rows = |field: &str| data[field].as_array().is_some_and(|rows| !rows.is_empty());
    let live_inventory_complete =
        run_error.is_none() && record_error.is_none() && !has_rows("unattributed_runs");
    let unpermitted = record_error.is_none() && has_rows("live_feeder_runs");
    // What keeps the placements from being compared; the start record is no part of that.
    let gap = registry
        .err()
        .or(sample_error)
        .or(run_error)
        .or_else(|| {
            (data["evaluated"] == 0)
                .then(|| "no evaluated feeder shadow tick in the last 30 minutes".into())
        })
        .or_else(|| has_rows("failed_ticks").then(|| "scheduled feeder shadow failed".into()))
        .or_else(|| has_rows("unattributed_runs").then(|| "writer origin is unattributed".into()));
    let compared = gap.is_none();
    let differs = compared && (has_rows("shadow_only") || has_rows("placed_only"));
    // Without the start record no writer can be told from a permitted one.
    if record_error.is_some() {
        data["live_feeder_runs"] = Value::Null;
    }
    let blind = gap.or(record_error);
    let mut signals = Vec::new();
    if unpermitted {
        signals.push(Signal::new(
            LIVE_FEEDER,
            Severity::Urgent,
            "live feeder writer without a permitted start on record",
        ));
    }
    if records == Some(false) {
        signals.push(Signal::new(
            NO_RECORD,
            Severity::Warn,
            "feeder unit runs but writes no shadow record",
        ));
    }
    if blind.is_some() {
        signals.push(Signal::new(
            "coverage",
            Severity::Warn,
            "feeder shadow comparison has incomplete coverage",
        ));
    }
    if differs {
        signals.push(Signal::new(
            "disagreement",
            Severity::Warn,
            "feeder shadow differs from actual placements",
        ));
    }
    data["coverage_gap"] = json!(blind);
    data["comparison_complete"] = json!(compared);
    data["live_inventory_complete"] = json!(live_inventory_complete);
    data["unit_records"] = json!(records);
    for signal in &mut signals {
        signal.evidence = data.clone();
    }
    Ok(Observation {
        signals,
        data,
        // An unknown recording state must not count toward clearing its finding.
        complete: blind.is_none() && records.is_some(),
        blind,
    })
}

/// Exclude dry rows, unstarted work and copies of a remote writer record.
fn placed_writer(row: &Value) -> bool {
    row["role"] == "implement"
        && row["dry_run"] != true
        && !matches!(
            row["status"].as_str(),
            Some("dry_run" | "refused" | "queued" | "queue_claimed" | "planned" | "skipped")
        )
        && row["overflow_remote"] != true
        && row["origin_receipt"] != true
}

/// A launch the spawner holds in its queue: not placed yet, and not a missed proposal either.
fn waiting_writer(row: &Value) -> bool {
    row["role"] == "implement"
        && row["dry_run"] != true
        && matches!(
            row["status"].as_str(),
            Some("queued" | "queue_claimed" | "planned")
        )
        && row["overflow_remote"] != true
        && row["origin_receipt"] != true
}

/// Compare recent starts and inspect every active writer.
fn origin_in_scope(row: &Value, window: &std::ops::RangeInclusive<i64>) -> bool {
    placed_writer(row)
        && (row["status"]
            .as_str()
            .is_some_and(|status| !pg_worker_core::run::record::is_terminal_status(status))
            || started_in_window(row, window))
}

/// Test the historical comparison window separately from current run status.
fn started_in_window(row: &Value, window: &std::ops::RangeInclusive<i64>) -> bool {
    row["started"]
        .as_f64()
        .is_some_and(|at| window.contains(&(at as i64)))
}

/// The status file a writer record was launched with.
fn status_path(row: &Value) -> Option<&str> {
    row["card"]["writer_status_path"]
        .as_str()
        .or_else(|| row["writer_status_path"].as_str())
}

/// The feeder's reserved review artifact and lane together identify its launches.
fn feeder_origin(row: &Value) -> Option<bool> {
    let status = status_path(row);
    if status
        .and_then(|path| report_run(Path::new(path)))
        .is_some()
    {
        return Some(true);
    }
    let lane = row["push_ref"]
        .as_str()
        .or_else(|| row["card"]["push_ref"].as_str())
        .or_else(|| row["pushed"].as_str())?;
    if !lane.starts_with("refs/heads/lane/feeder-") {
        return Some(false);
    }
    let status = status?;
    let dir = Path::new(status).parent()?.file_name()?.to_str()?;
    dir.starts_with("status-").then_some(true)
}

/// Compare distinct batch placements by host and retain idle slots and stop reasons.
fn comparison(
    samples: &[Shadow],
    runs: &[Value],
    permitted: &BTreeSet<String>,
    known: &KnownNames,
    host: &str,
    now: i64,
) -> Value {
    let window = now.saturating_sub(WINDOW_SECONDS)..=now;
    let recent: Vec<_> = samples
        .iter()
        .filter(|row| window.contains(&row.at))
        .collect();
    let evaluated = |row: &Shadow| !matches!(row.outcome, Outcome::Unavailable | Outcome::Legacy);
    let mut shadow = BTreeSet::new();
    let mut not_compared = BTreeSet::new();
    for row in &recent {
        let proposals = if evaluated(row) {
            &mut shadow
        } else {
            &mut not_compared
        };
        proposals.extend(
            row.batches
                .iter()
                .map(|keys| (host_id(&row.host, known), keys.clone())),
        );
    }
    not_compared.retain(|pair| !shadow.contains(pair));
    let origins = || runs.iter().filter(|row| origin_in_scope(row, &window));
    let real = || {
        runs.iter()
            .filter(|row| placed_writer(row) && started_in_window(row, &window))
    };
    let pair = |row| {
        let row: &Value = row;
        let mut keys = item_keys(row);
        if keys.is_empty() {
            keys = item_keys(&row["card"]);
        }
        let placement = row["placement_host"]
            .as_str()
            .or_else(|| row["host"].as_str())
            .unwrap_or(host);
        (!keys.is_empty()).then_some((host_id(placement, known), keys))
    };
    let placements_seen: BTreeSet<_> = real().filter_map(pair).collect();
    let waiting: BTreeSet<_> = runs
        .iter()
        .filter(|row| waiting_writer(row))
        .filter_map(pair)
        .collect();
    for queued in waiting.difference(&placements_seen) {
        if shadow.remove(queued) {
            not_compared.insert(queued.clone());
        }
    }
    let placements = |pairs: Vec<&(String, Vec<String>)>| {
        pairs
            .into_iter()
            .map(|(host, keys)| json!({"host":host,"items":keys}))
            .collect::<Vec<_>>()
    };
    let idle: Vec<_> = recent
        .iter()
        .filter(|row| row.idle_slots > 0 || row.batches.is_empty())
        .map(|row| {
            json!({"at":row.at,"host":host_id(&row.host, known),"slots":row.idle_slots,
                         "reason":row.reason,"refusals":row.refusals})
        })
        .collect();
    json!({
        "window_seconds": WINDOW_SECONDS,
        "samples": recent.len(),
        "latest_at": recent.iter().map(|row| row.at).max(),
        "evaluated": recent.iter().filter(|row| evaluated(row)).count(),
        "failed_ticks": recent.iter().filter(|row| row.outcome == Outcome::Unavailable)
            .map(|row| json!({"host":host_id(&row.host, known),"at":row.at,
                "reason_code":row.reason_code,"reason":row.reason}))
            .collect::<Vec<_>>(),
        "live_feeder_runs": origins().filter(|row| feeder_origin(row) == Some(true))
            .filter(|row| status_path(row).is_none_or(|path| !permitted.contains(path)
                || !status_matches(Path::new(path), row["run_id"].as_str())))
            .map(|row| {
                let mut items = item_keys(row);
                if items.is_empty() { items = item_keys(&row["card"]); }
                let host = row["host"].as_str().map(|host| host_id(host, known));
                json!({"run_id":row["run_id"],"items":items,"host":host})
            })
            .collect::<Vec<_>>(),
        "unattributed_runs": origins().filter(|row| feeder_origin(row).is_none())
            .map(|row| row["run_id"].clone()).collect::<Vec<_>>(),
        "matched": shadow.intersection(&placements_seen).count(),
        "shadow_only": placements(shadow.difference(&placements_seen).collect()),
        "placed_only": placements(placements_seen.difference(&shadow)
            .filter(|pair| !not_compared.contains(*pair)).collect()),
        "not_compared": not_compared.len(),
        "idle": idle
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One pick booking permits only the run named in the report directory.
    #[test]
    fn a_pick_start_requires_its_own_booking() {
        let status = "/fixture/reviews/status-pick-run-booked/status.txt";
        let run = |id, path| {
            json!({"started":2001.5,"host":"fixture","role":"implement",
            "run_id":id,"status":"running","push_ref":"refs/heads/lane/feeder-fixture",
            "writer_status_path":path})
        };
        let runs = [
            run("run-booked", status),
            run("run-other", status),
            run(
                "run-unbooked",
                "/fixture/reviews/status-pick-run-unbooked/status.txt",
            ),
        ];
        let report = comparison(
            &[],
            &runs,
            &BTreeSet::from([status.to_owned()]),
            &KnownNames::default(),
            "fixture",
            2010,
        );
        let ids: Vec<_> = report["live_feeder_runs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["run_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["run-other", "run-unbooked"]);
    }

    /// A start record that rotates right after the first read of either file.
    struct Rotating {
        before: crate::oversight::probe_fake::FakeProbe,
        after: crate::oversight::probe_fake::FakeProbe,
        read: std::sync::atomic::AtomicBool,
    }

    impl crate::oversight::probe::Probe for Rotating {
        fn file_chunk(
            &self,
            path: &Path,
            expected: Option<(u64, u64)>,
            offset: u64,
        ) -> std::io::Result<Option<crate::oversight::probe::FileRead>> {
            let rotated = self.read.swap(true, std::sync::atomic::Ordering::SeqCst);
            let files = if rotated { &self.after } else { &self.before };
            files.file_chunk(path, expected, offset)
        }
        fn stat(&self, path: &Path) -> Result<Option<crate::oversight::probe::Metadata>, String> {
            self.before.stat(path)
        }
        fn list_dir(&self, path: &Path) -> Result<Vec<std::path::PathBuf>, String> {
            self.before.list_dir(path)
        }
        fn run_within(
            &self,
            program: &str,
            args: &[&str],
            limit: std::time::Duration,
        ) -> Result<crate::oversight::probe::CommandOutput, String> {
            self.before.run_within(program, args, limit)
        }
        fn statvfs(&self, path: &Path) -> Result<crate::oversight::probe::Disk, String> {
            self.before.statvfs(path)
        }
        fn http_get(&self, path: &str, authenticated: bool) -> Result<Vec<u8>, String> {
            self.before.http_get(path, authenticated)
        }
        fn keeper_view(&self, path: &str, limit: std::time::Duration) -> Result<Vec<u8>, String> {
            self.before.keeper_view(path, limit)
        }
    }

    /// A permission that moves to the kept list between the two reads is still seen.
    #[test]
    fn a_permission_that_rotates_between_the_reads_is_seen() {
        let home = Path::new("/fixture");
        let state = home.join(".local/state/plangraph/feeder");
        let row = r#"{"event":"start","status_path":"/fixture/status-a/status.txt"}"#;
        let mut before = crate::oversight::probe_fake::FakeProbe::default();
        before.file(state.join(RECORD), 1, 0, format!("{row}\n"));
        let mut after = crate::oversight::probe_fake::FakeProbe::default();
        after.file(state.join(RECORD), 2, 0, "");
        after.file(
            state.join(PERMITTED),
            3,
            0,
            "/fixture/status-a/status.txt\n",
        );
        let probe = Rotating {
            before,
            after,
            read: Default::default(),
        };
        let permitted = permitted_starts(&probe, home).unwrap();
        assert!(permitted.contains("/fixture/status-a/status.txt"));
    }

    /// A batch placed on the wrong host disagrees even when its items match.
    #[test]
    fn reports_host_mismatches_and_idle_slots_within_the_window() {
        let samples: Vec<Shadow> = serde_json::from_value(json!([
            {"at":2000,"host":"fixture-a","outcome":"proposed","batches":[["demo:A","demo:B"],["demo:C"],["demo:QUEUE"]],
             "idle_slots":1,"reason":"ram","refusals":["ram"]},
            {"at":100,"host":"fixture-a","outcome":"proposed","batches":[["demo:OLD"]],
             "idle_slots":0,"reason":"eligible","refusals":[]}
        ]))
        .unwrap();
        let runs = [
            json!({"started":2001.5,"host":"fixture-b","role":"implement",
                   "card":{"item_keys":["demo:B","demo:A"]}}),
            json!({"started":2004,"role":"implement","item_key":"demo:C"}),
            json!({"started":100,"role":"implement","item_key":"demo:OLD"}),
            json!({"started":2004,"role":"review","item_key":"demo:D"}),
            json!({"started":2004,"role":"implement","host":"fixture-a",
                   "status":"refused","item_keys":["demo:A","demo:B"]}),
            json!({"started":2004,"role":"implement","dry_run":true,"item_key":"demo:DRY"}),
            json!({"started":2004,"role":"implement","status":"queued","item_key":"demo:QUEUE"}),
        ];
        let known = KnownNames::new();
        let row = comparison(&samples, &runs, &BTreeSet::new(), &known, "fixture-a", 2005);
        assert_eq!(row["matched"], 1);
        assert_eq!(
            row["shadow_only"],
            json!([{"host":"fixture-a","items":["demo:A","demo:B"]}])
        );
        assert_eq!(
            row["placed_only"],
            json!([{"host":"fixture-b","items":["demo:A","demo:B"]}])
        );
        assert_eq!(
            row["not_compared"], 1,
            "a queued launch is not a missed proposal"
        );
        assert_eq!(row["idle"][0]["slots"], 1);
        assert_eq!(row["idle"][0]["reason"], "ram");
        assert_eq!(row["samples"], 1);
    }

    /// A proposal of an unevaluated tick is no evidence for or against a placement.
    #[test]
    fn a_batch_proposed_only_by_a_stale_quota_tick_is_not_compared() {
        let samples: Vec<Shadow> = serde_json::from_value(json!([
            {"at":2000,"host":"fixture-a","batches":[["demo:A"]],"idle_slots":0,
             "reason":"eligible","refusals":[],"notices":["quota_stale: fixture"],
             "outcome":"unavailable","reason_code":"source_unavailable"}
        ]))
        .unwrap();
        let runs = [json!({"started":2001,"host":"fixture-a","role":"implement",
                           "item_key":"demo:A"})];
        let known = KnownNames::new();
        let row = comparison(&samples, &runs, &BTreeSet::new(), &known, "fixture-a", 2005);
        assert_eq!(row["evaluated"], 0);
        assert_eq!(row["matched"], 0);
        assert_eq!(row["placed_only"], json!([]));
        assert_eq!(row["shadow_only"], json!([]));
        assert_eq!(row["not_compared"], 1);
    }

    /// A record of a computer that calls itself by a former name is read under its id.
    #[test]
    fn a_former_host_name_in_a_record_is_the_current_computer() {
        let [_, (former, id), ..] = crate::feeder::FORMER_HOST_NAMES;
        let samples: Vec<Shadow> = serde_json::from_value(json!([
            {"at":2000,"host":former,"outcome":"proposed","batches":[["demo:A"]],
             "idle_slots":1,"reason":"ram","refusals":["ram"]}
        ]))
        .unwrap();
        let runs = [json!({"started":2001,"host":id,"role":"implement",
                           "item_key":"demo:A"})];
        let known = KnownNames::new();
        let row = comparison(&samples, &runs, &BTreeSet::new(), &known, former, 2005);
        assert_eq!(row["matched"], 1);
        assert_eq!(row["shadow_only"], json!([]));
        assert_eq!(row["placed_only"], json!([]));
        assert_eq!(row["idle"][0]["host"], id);
    }
}
