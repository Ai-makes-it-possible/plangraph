//! Detect total review-routing outages from the scheduled sweep and recent run records.
use pg_worker_core::run::{finalize::now, record_io::atomic_write_private};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, BufReader, Write},
    path::Path,
    process::Stdio,
};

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
    // systemd bounds the sweep. Scrub all diagnostics before publishing them.
    let mut child = crate::adapter::command(false)
        .map_err(|error| error.into_error_data().message.into_owned())?
        .arg("--state")
        .arg(state)
        .args(["probe", "--all-reviewers", "--timeout", "120", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let stderr = child.stderr.take().expect("piped probe diagnostics");
    let result = std::thread::scope(|scope| {
        let journal = scope.spawn(move || {
            pg_worker_core::redact::forward_diagnostics(BufReader::new(stderr), io::stderr().lock())
        });
        let result = child.wait_with_output();
        journal.join().expect("probe diagnostic thread")?;
        result
    })
    .map_err(|error| error.to_string())?;
    let probe = serde_json::from_slice(&result.stdout).unwrap_or(Value::Null);
    let timestamp = now();
    let records = crate::records::run_record_paths(state)
        .filter_map(|path| pg_spawnd::record_file::read_json(&path).ok());
    let alerts = observe(state, &probe, launches(records, timestamp), timestamp);
    out.write_all(&result.stdout)
        .map_err(|error| error.to_string())?;
    for alert in alerts? {
        eprintln!("ALERT {alert}");
    }
    Ok(result.status.code().unwrap_or(1))
}

/// Count non-preview review records started within the trailing day.
fn launches(records: impl IntoIterator<Item = Value>, now: f64) -> (usize, usize) {
    records
        .into_iter()
        .filter(|record| {
            record["role"] == "review"
                && record["dry_run"] != true
                && !matches!(record["status"].as_str(), Some("dry_run" | "queued"))
                && (record["review_launch"] == true
                    || record["placement"].is_object()
                    || record["job_id"].is_string()
                    || record["chosen_leg"].is_object()
                    || record["attempts"]
                        .as_array()
                        .is_some_and(|rows| !rows.is_empty())
                    || record["status"] == "limited"
                    || host_refusal(record))
                && record["started"]
                    .as_f64()
                    .is_some_and(|started| started > now - DAY && started <= now)
        })
        .fold((0, 0), |(total, refused), row| {
            let rejected =
                matches!(row["status"].as_str(), Some("refused" | "limited")) || host_refusal(&row);
            (total + 1, refused + usize::from(rejected))
        })
}

/// Recognize admission failures recorded as failed by both launch transports.
fn host_refusal(record: &Value) -> bool {
    let unavailable = |reason: &str| {
        ["not_served_on_host", "harness_missing", "client_missing"]
            .iter()
            .any(|prefix| {
                reason == *prefix
                    || reason
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with(':'))
            })
    };
    record["status"] == "failed"
        && (record["reason"].as_str().is_some_and(unavailable)
            || record["skipped"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|skip| {
                    ["reason", "skip_reason"]
                        .iter()
                        .any(|key| skip[key].as_str().is_some_and(unavailable))
                }))
}

/// Book one completed sweep and update the two deduplicated routing alarms.
fn observe(
    state: &Path,
    probe: &Value,
    (total, refused): (usize, usize),
    timestamp: f64,
) -> Result<Vec<&'static str>, String> {
    let Some(rows) = probe["probes"]
        .as_array()
        .filter(|rows| !rows.is_empty() && rows.iter().all(|row| row["ok"].is_boolean()))
    else {
        return Ok(Vec::new());
    };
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
    let all_refused = rows.iter().all(|row| row["ok"] == false);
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
    for (cause, condition, count) in [
        (PROBE_CAUSE, Some(consecutive >= SWEEPS), consecutive),
        (
            LAUNCH_CAUSE,
            (total > 0).then_some(total == refused),
            refused as u64,
        ),
    ] {
        let Some(active) = condition else { continue };
        let record = json!({"alert":cause,"count":count,"observed_at":timestamp});
        let path = dir.join(format!("{cause}.json"));
        let outbox = state.join("watchdog/outbox").join(format!("{cause}.json"));
        if active && !path.exists() {
            let event = json!({"kind":"alert","recipient":"routing","rule":cause,
                               "count":count,"observed_at":timestamp,"reason":cause});
            atomic_write_private(&outbox, event.to_string().as_bytes())
                .map_err(|error| error.to_string())?;
        }
        if crate::manage_key_alert::update_alert(&path, cause, active.then_some(&record))? {
            emitted.push(cause);
        }
    }
    Ok(emitted)
}

#[cfg(test)]
#[path = "review_probe_alarm_tests.rs"]
mod tests;
