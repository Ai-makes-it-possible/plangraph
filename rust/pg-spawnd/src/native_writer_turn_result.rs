//! Interpret the events emitted by one Codex process.
use super::retry::valid_session;
use crate::native_writer::quota::{self, Limit};
use chrono::{Datelike, Local};
use pg_worker_core::host_readiness::{bwrap_start_failure, sandbox_unavailable};
use serde_json::Value;
use std::{io::BufRead, process::ExitStatus};

#[derive(Debug)]
pub(super) struct Interruption {
    pub session: String,
    pub retry_at: i64,
}

#[derive(Debug)]
pub(super) enum Failure {
    Other(String),
    Quota {
        limit: Limit,
        interruption: Option<Interruption>,
    },
}

impl From<String> for Failure {
    fn from(error: String) -> Self {
        Self::Other(error)
    }
}

impl Failure {
    pub(super) fn reason(self) -> String {
        match self {
            Self::Other(reason) => reason,
            Self::Quota { limit, .. } => limit.error(),
        }
    }
}

fn provider_limit(message: &str) -> bool {
    let message = message.trim();
    let message = message
        .strip_prefix("ERROR: ")
        .or_else(|| message.strip_prefix("Error: "))
        .unwrap_or(message);
    message.starts_with("You've hit your usage limit.")
        || message.starts_with("You’ve hit your usage limit.")
}

fn reset_at(message: &str, observed: i64) -> Option<i64> {
    let (stamp, mut epoch) = quota::wall_clock_reset(message, observed as f64)?;
    if stamp.as_bytes().first()?.is_ascii_digit() {
        epoch = quota::wall_clock_reset(message, (observed.div_euclid(60) * 60 - 1) as f64)?.1;
    }
    if !message.trim().trim_end_matches('.').ends_with(stamp) {
        return None;
    }
    let local = chrono::DateTime::from_timestamp(observed, 0)?.with_timezone(&Local);
    let epoch = epoch.or_else(|| {
        let (date, clock) = stamp.split_at(stamp[..stamp.find(':')?].rfind(' ')?);
        if local.month() != 12
            || !date.to_ascii_lowercase().starts_with("jan")
            || date.split_whitespace().count() != 2
        {
            return None;
        }
        let with_year = format!("try again at {date} {}{clock}", local.year() + 1);
        quota::wall_clock_reset(&with_year, observed as f64)?.1
    })?;
    let reset = chrono::DateTime::from_timestamp(epoch, 0)?.with_timezone(&Local);
    let unambiguous = reset
        .naive_local()
        .and_local_timezone(Local)
        .single()
        .is_some();
    (unambiguous && epoch >= observed.div_euclid(60) * 60).then_some(epoch.max(observed))
}

/// Only a canonical terminal failure on a started, identified turn can authorize retry.
pub(super) fn turn_result_at(
    mut log: impl BufRead,
    status: ExitStatus,
    session: Option<&str>,
    observed: Option<impl Fn(u64) -> i64>,
) -> Result<String, Failure> {
    let mut completed = false;
    let mut started = false;
    let mut failed = false;
    let mut ambiguous = false;
    let mut working_shell = false;
    let mut sandbox_error = None;
    let mut quota = None;
    let mut retry_at = None;
    let mut thread_id = session.map(str::to_owned);
    let mut offset = 0;
    let mut line = String::new();
    loop {
        line.clear();
        let bytes = log
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        if bytes == 0 {
            break;
        }
        offset += bytes as u64;
        if quota.is_none() && (observed.is_none() || provider_limit(&line)) {
            quota = quota::from_log_line(&line);
        }
        let Ok(event) = serde_json::from_str::<Value>(&line) else {
            if let Some(error) = bwrap_start_failure(&line) {
                sandbox_error = Some(sandbox_unavailable(error));
            }
            continue;
        };
        let item = &event["item"];
        match event["type"].as_str() {
            Some("item.completed") if item["type"] == "command_execution" => {
                if item["exit_code"].as_i64() == Some(0) {
                    working_shell = true;
                } else if let Some(error) = item["aggregated_output"]
                    .as_str()
                    .and_then(bwrap_start_failure)
                {
                    sandbox_error = Some(sandbox_unavailable(error));
                }
            }
            Some("thread.started") => {
                let actual = event["thread_id"].as_str();
                ambiguous |= started
                    || actual.is_none_or(str::is_empty)
                    || thread_id.as_deref().is_some_and(|id| actual != Some(id));
                if observed.is_none() || thread_id.is_none() {
                    thread_id = actual.map(str::to_owned);
                }
            }
            Some("turn.started") => {
                ambiguous |= started || failed || completed;
                started = true;
            }
            Some("turn.completed") => completed = true,
            Some(kind @ ("turn.failed" | "error")) if observed.is_some() => {
                let message = if kind == "turn.failed" {
                    ambiguous |= failed || completed;
                    failed = true;
                    &event["error"]["message"]
                } else {
                    &event["message"]
                };
                if let Some(message) = message.as_str().filter(|message| provider_limit(message)) {
                    quota = quota.or_else(|| quota::classify(message));
                    if let Some(observe) = observed.as_ref().filter(|_| kind == "turn.failed") {
                        let at = event["timestamp"]
                            .as_str()
                            .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
                            .map_or_else(|| observe(offset), |stamp| stamp.timestamp());
                        retry_at = reset_at(message, at);
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(error) = sandbox_error.filter(|_| !working_shell) {
        return Err(error.into());
    }
    let eligible =
        observed.is_none() || (!ambiguous && !status.success() && status.code().is_some());
    if let Some(limit) = quota.filter(|_| !completed && eligible) {
        let interruption = thread_id
            .filter(|id| started && failed && valid_session(id))
            .zip(retry_at)
            .map(|(session, retry_at)| Interruption { session, retry_at });
        return Err(Failure::Quota {
            limit,
            interruption,
        });
    }
    if !status.success() {
        return Err(format!("codex failed: {status}").into());
    }
    if !completed || (observed.is_some() && failed) {
        return Err("codex ended without a result line".to_owned().into());
    }
    if observed.is_some() && ambiguous {
        return Err("codex reported inconsistent session or turn events"
            .to_owned()
            .into());
    }
    let actual = thread_id.ok_or_else(|| "codex did not report a session id".to_owned())?;
    if session.is_some_and(|expected| expected != actual) {
        return Err("codex reported a different session during resume"
            .to_owned()
            .into());
    }
    Ok(actual)
}
