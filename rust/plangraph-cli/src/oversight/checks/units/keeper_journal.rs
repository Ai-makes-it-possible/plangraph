//! The Keeper writes every line at info priority, so its errors are read from the text: a
//! Traceback, a logger line or a failure the Keeper names becomes a finding, whatever its count.
use super::{normalize, Unit};
use crate::deploy_manifest::Scope;
use crate::oversight::finding::{Severity, Signal};
use crate::oversight::probe::Probe;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub(super) const UNIT: &str = "plangraph-keeper.service";

/// Counted timing, hang-up and request record lines, which report no error.
const ROUTINE: [&str; 5] = [
    "lock_wait",
    "lock_hold",
    "snapshot_build",
    "client_hangup",
    "merge_close_named",
];
/// Words by which a line of the Keeper's own says that something failed.
const FAILURE: [&str; 11] = [
    "error",
    "failed",
    "cannot",
    "could not",
    "exception",
    "not usable",
    "not written",
    "warning",
    "fatal",
    "refused",
    "unavailable",
];

#[derive(Default)]
struct Reader {
    traceback: bool,
    /// The next Traceback belongs to the one before it.
    chained: bool,
    found: BTreeMap<String, Logged>,
}

struct Logged {
    count: i64,
    latest_micros: Option<i64>,
}

impl Reader {
    /// Group a journal line with its traceback or normalized warning.
    fn line(&mut self, line: &str, micros: Option<i64>) {
        let indented = line.starts_with(char::is_whitespace) || line.is_empty();
        if self.traceback {
            // The first line at the margin after the frames names the exception.
            if !indented {
                self.traceback = false;
                if !std::mem::take(&mut self.chained) {
                    self.record(&format!("Traceback: {line}"), micros);
                }
            }
        } else if line.starts_with("Traceback (most recent call last)") {
            self.traceback = true;
        } else if line.starts_with("During handling of the above exception")
            || line.starts_with("The above exception was the direct cause")
        {
            self.chained = true;
        } else if !indented && !routine(line) {
            self.record(line, micros);
        }
    }

    /// Keep the newest timestamp only when every occurrence has a readable time.
    fn record(&mut self, text: &str, micros: Option<i64>) {
        let text = normalize(text);
        if !text.is_empty() {
            self.found
                .entry(text)
                .and_modify(|logged| {
                    logged.count += 1;
                    logged.latest_micros = logged
                        .latest_micros
                        .zip(micros)
                        .map(|(left, right)| left.max(right));
                })
                .or_insert(Logged {
                    count: 1,
                    latest_micros: micros,
                });
        }
    }
}

fn routine(line: &str) -> bool {
    // The dashes and the heading that `socketserver` prints around a Traceback.
    if line.bytes().all(|byte| byte == b'-')
        || line.starts_with("Exception occurred during processing of request")
    {
        return true;
    }
    let own = line.strip_prefix("keeper: ");
    let word = own.unwrap_or(line).split(' ').next().unwrap_or_default();
    if word.ends_with("_timing") || ROUTINE.contains(&word) {
        return true;
    }
    let Some(rest) = own else {
        // The native scan counts the release receipts it read in a line of bare JSON.
        return serde_json::from_str::<Value>(line)
            .is_ok_and(|record| record["event"] == "merge_refresh_release_snapshot");
    };
    // A success may count no failure, or recall the ones before it.
    let rest = rest.to_ascii_lowercase().replace(" failed=0 ", " ");
    rest.starts_with("snapshot build recovered")
        || !FAILURE.iter().any(|failure| rest.contains(failure))
}

/// One finding for each distinct error of the last hour, with its text and count.
pub(super) fn signals(probe: &dyn Probe, unit: &Unit) -> Result<Vec<Signal>, String> {
    let scope = match unit.scope {
        Scope::User => "--user",
        Scope::System => "--system",
    };
    let mut reader = Reader::default();
    probe.lines(
        "journalctl",
        &[
            scope,
            "-u",
            &unit.name,
            "--since",
            "-60min",
            "--output=json",
            "--output-fields=MESSAGE,SYSLOG_IDENTIFIER",
            "--no-pager",
        ],
        &mut |row| {
            let row: Value = serde_json::from_str(row).map_err(std::io::Error::other)?;
            // The manager's own lines about the unit are other checks' business.
            if row["SYSLOG_IDENTIFIER"] != "systemd" {
                if let Some(message) = row["MESSAGE"].as_str() {
                    let micros = row["__REALTIME_TIMESTAMP"]
                        .as_str()
                        .and_then(|value| value.parse().ok());
                    reader.line(message, micros);
                }
            }
            Ok(())
        },
    )?;
    Ok(reader
        .found
        .into_iter()
        .map(|(text, logged)| {
            let count = logged.count;
            let hash = format!("{:x}", Sha256::digest(text.as_bytes()));
            let mut signal = Signal::new(
                &unit.name,
                Severity::Warn,
                &format!("{} logged {count} times: {text}", unit.name),
            );
            signal.subject = format!("{}:{}", unit.name, &hash[..12]);
            signal.key = Some(format!("timer.noisy:{}:{}", unit.key(), &hash[..12]));
            signal.evidence = json!({"unit": unit.name, "count": count, "text": text});
            if let Some(micros) = logged.latest_micros {
                signal.evidence["latest_micros"] = json!(micros);
            }
            signal
        })
        .collect())
}
