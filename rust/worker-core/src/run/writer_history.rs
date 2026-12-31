//! Ended writer attempt evidence for feeder and native admission.
use crate::hosts::HostRegistry;
use chrono::{DateTime, FixedOffset, TimeDelta, Utc};
use serde_json::Value;
use std::time::Instant;

/// Window in which a successful writer can clear the local canary.
pub const WRITER_HISTORY_WINDOW_SECONDS: i64 = 86_400;

/// A completed implementing attempt from Keeper history.
pub struct EndedWriterAttempt<'a> {
    pub host: &'a str,
    pub started: DateTime<FixedOffset>,
    pub ended: DateTime<FixedOffset>,
    pub class: &'a str,
    pub item: Option<&'a str>,
}

impl<'a> EndedWriterAttempt<'a> {
    /// Read a classified writer attempt whose end follows its start.
    pub fn parse(row: &'a Value) -> Option<Self> {
        if row["role"] != "implement" {
            return None;
        }
        let stamp = |value: &Value| DateTime::parse_from_rfc3339(value.as_str()?).ok();
        let started = stamp(&row["started_at"])?;
        let ended = stamp(&row["ended_at"])?;
        if started > ended {
            return None;
        }
        Some(Self {
            host: row["host"].as_str()?,
            started,
            ended,
            class: row["exit_class"]
                .as_str()
                .filter(|class| !class.is_empty())?,
            item: row["item"].as_str(),
        })
    }
}

/// Judge the result of a bounded Keeper read at native admission.
/// The caller supplies the trusted local host and the cap from the admitted card.
pub fn proves_recent_local_writer(
    answer: Option<&Value>,
    local_host: &str,
    registry: Option<&HostRegistry>,
    sealed_cap: Option<u64>,
    deadline: Instant,
) -> bool {
    if sealed_cap.is_none_or(|cap| cap <= 1) || Instant::now() >= deadline {
        return false;
    }
    let Some(rows) = answer.and_then(Value::as_array) else {
        return false;
    };
    let Some(registry) = registry else {
        return false;
    };
    let Some(local) = registry.resolve(local_host) else {
        return false;
    };
    let window = TimeDelta::seconds(WRITER_HISTORY_WINDOW_SECONDS);
    let proven = rows
        .iter()
        .take_while(|_| Instant::now() < deadline)
        .filter_map(EndedWriterAttempt::parse)
        .any(|row| {
            if row.class != "ok"
                || !registry
                    .resolve(row.host)
                    .is_some_and(|host| host.id == local.id)
            {
                return false;
            }
            let age = Utc::now() - row.ended.with_timezone(&Utc);
            age >= TimeDelta::zero() && age <= window
        });
    proven && Instant::now() < deadline
}
