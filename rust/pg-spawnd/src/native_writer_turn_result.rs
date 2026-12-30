//! Interpret the events emitted by one Codex process.
use super::retry::valid_session;
use crate::native_writer::quota::{self, Limit};
use pg_worker_core::host_readiness::{bwrap_start_failure, sandbox_unavailable};
use serde_json::Value;
use std::{fmt, io::BufRead, process::ExitStatus};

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

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Other(reason) => formatter.write_str(reason),
            Self::Quota { limit, .. } => formatter.write_str(&limit.error()),
        }
    }
}

fn provider_limit(message: &str) -> bool {
    let message = message.strip_prefix("ERROR: ").unwrap_or(message);
    message.starts_with("You've hit your usage limit.")
        || message.starts_with("You’ve hit your usage limit.")
}

fn quota_event(line: &str, message: &Value) -> Option<Limit> {
    message.as_str().filter(|message| provider_limit(message))?;
    quota::from_log_line(line)
}

/// Only a canonical terminal failure on a started, identified turn can authorize retry.
pub(super) fn turn_result(
    log: impl BufRead,
    status: ExitStatus,
    session: Option<&str>,
) -> Result<String, Failure> {
    let mut completed = false;
    let mut started = false;
    let mut failed = false;
    let mut ambiguous = false;
    let mut working_shell = false;
    let mut sandbox_error = None;
    let mut quota = None;
    let mut thread_id = session.map(str::to_owned);
    for line in log.lines() {
        let line = line.map_err(|error| error.to_string())?;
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
                let actual = event["thread_id"].as_str().filter(|id| !id.is_empty());
                ambiguous |= started
                    || actual.is_none()
                    || thread_id.as_deref().is_some_and(|id| actual != Some(id));
                if thread_id.is_none() {
                    thread_id = actual.map(str::to_owned);
                }
            }
            Some("turn.started") => {
                ambiguous |= started || failed || completed;
                started = true;
                quota = None;
            }
            Some("turn.completed") => completed = true,
            Some("turn.failed") => {
                ambiguous |= failed || completed;
                failed = true;
                quota = quota_event(&line, &event["error"]["message"]);
            }
            Some("error") if !started && !failed => {
                quota = quota_event(&line, &event["message"]);
            }
            _ => {}
        }
    }
    if let Some(error) = sandbox_error.filter(|_| !working_shell) {
        return Err(error.into());
    }
    if !status.success() {
        if let Some(limit) = quota.filter(|_| !completed && !ambiguous && status.code().is_some()) {
            let interruption = thread_id
                .filter(|id| started && failed && valid_session(id))
                .zip(limit.reset_epoch.filter(|_| {
                    limit
                        .reset
                        .as_deref()
                        .is_some_and(|stamp| limit.line.trim_end_matches('.').ends_with(stamp))
                }))
                .filter(|(_, retry_at)| {
                    chrono::DateTime::from_timestamp(*retry_at, 0).is_some_and(|time| {
                        time > chrono::Utc::now()
                            && time
                                .with_timezone(&chrono::Local)
                                .naive_local()
                                .and_local_timezone(chrono::Local)
                                .single()
                                .is_some()
                    })
                })
                .map(|(session, retry_at)| Interruption { session, retry_at });
            return Err(Failure::Quota {
                limit,
                interruption,
            });
        }
        return Err(format!("codex failed: {status}").into());
    }
    if !completed || failed {
        return Err("codex ended without a result line".to_owned().into());
    }
    if ambiguous {
        return Err("codex reported inconsistent session or turn events"
            .to_owned()
            .into());
    }
    thread_id.ok_or_else(|| "codex did not report a session id".to_owned().into())
}
