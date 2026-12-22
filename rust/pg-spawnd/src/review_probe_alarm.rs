//! Detect total review-routing outages from the scheduled sweep and recent run records.
use pg_worker_core::run::{finalize::now, record_io::atomic_write_private};
use serde_json::{json, Value};
use std::{fs, io::Write, path::Path, time::Duration};

const SWEEPS: u64 = 4;
const DAY: f64 = 24.0 * 60.0 * 60.0;
const PROBE_CAUSE: &str = "review_probe_routes_refused";
const LAUNCH_CAUSE: &str = "review_launches_refused";

/// Run the existing review sweep and preserve its output and exit code for systemd.
pub(crate) fn execute(args: &[std::ffi::OsString], out: &mut dyn Write) -> Result<i32, String> {
    let [flag, state] = args else {
        return Err("usage: pg-spawnd review-probe --state PATH".into());
    };
    if flag != "--state" || state.is_empty() {
        return Err("usage: pg-spawnd review-probe --state PATH".into());
    }
    let state = Path::new(state);
    let argv = ["probe", "--all-reviewers", "--timeout", "120", "--json"].map(str::to_owned);
    let (code, bytes, stderr) = crate::adapter::Adapter(state)
        .run(&argv, Duration::from_secs(30 * 60 + 45))
        .map_err(|error| error.into_error_data().message.into_owned())?;
    let probe = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let timestamp = now();
    let records = crate::records::run_record_paths(state)
        .filter_map(|path| pg_spawnd::record_file::read_json(&path).ok());
    let alerts = observe(state, &probe, launches(records, timestamp), timestamp);
    if !stderr.is_empty() {
        eprintln!("{stderr}");
    }
    out.write_all(&bytes).map_err(|error| error.to_string())?;
    for alert in alerts? {
        eprintln!("ALERT {alert}");
    }
    Ok(code)
}

/// Count non-preview review records started within the trailing day.
fn launches(records: impl IntoIterator<Item = Value>, now: f64) -> (usize, usize) {
    records
        .into_iter()
        .filter(|record| {
            record["role"] == "review"
                && record["dry_run"] != true
                && record["status"] != "dry_run"
                && record["started"]
                    .as_f64()
                    .is_some_and(|started| started > now - DAY && started <= now)
        })
        .fold((0, 0), |(total, refused), row| {
            (total + 1, refused + usize::from(row["status"] == "refused"))
        })
}

/// Book one completed sweep and update the two deduplicated routing alarms.
fn observe(
    state: &Path,
    probe: &Value,
    (total, refused): (usize, usize),
    timestamp: f64,
) -> Result<Vec<&'static str>, String> {
    let dir = state.join("alerts");
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("review-probe-sweeps.lock"))
        .map_err(|error| error.to_string())?;
    lock.lock().map_err(|error| error.to_string())?;
    let sweep_path = dir.join("review-probe-sweeps.json");
    let previous: Value = fs::read(&sweep_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let all_refused = probe["probes"]
        .as_array()
        .is_some_and(|rows| !rows.is_empty() && rows.iter().all(|row| row["ok"] == false));
    let consecutive = if all_refused {
        previous["consecutive"]
            .as_u64()
            .unwrap_or_default()
            .saturating_add(1)
    } else {
        0
    };
    let sweep = json!({"consecutive":consecutive,"all_refused":all_refused,
                       "observed_at":timestamp,"review_launches":total,"refused_launches":refused});
    atomic_write_private(&sweep_path, sweep.to_string().as_bytes())
        .map_err(|error| error.to_string())?;
    let mut emitted = Vec::new();
    for (cause, active, count) in [
        (PROBE_CAUSE, consecutive >= SWEEPS, consecutive),
        (LAUNCH_CAUSE, total > 0 && total == refused, refused as u64),
    ] {
        let record = json!({"alert":cause,"count":count,"observed_at":timestamp});
        let path = dir.join(format!("{cause}.json"));
        if crate::manage_key_alert::update_alert(&path, cause, active.then_some(&record))? {
            emitted.push(cause);
        }
    }
    Ok(emitted)
}

#[cfg(test)]
#[path = "review_probe_alarm_tests.rs"]
mod tests;
