//! Codex usage-limit classification for native writer turns: a turn that hit the limit is
//! a quota stop, never a failure worth relaunching on the same exhausted account.
use chrono::{Datelike, Local, NaiveDate, NaiveTime, TimeZone};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

/// Prefix of the writer-turn error that carries a usage-limit stop.
pub(crate) const PREFIX: &str = "quota_limited:";
/// Run exit code of a writer that stopped on a usage limit.
pub(crate) const EXIT: i32 = 11;
const PHRASE: &str = "hit your usage limit";

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Limit {
    /// The provider message, as reported.
    pub line: String,
    /// The reset time as the message spells it.
    pub reset: Option<String>,
    /// The reset time as seconds since the epoch, read in the host's local zone.
    pub reset_epoch: Option<i64>,
}

impl Limit {
    /// The reset time for the status line: UTC when it parsed, the message's text otherwise.
    pub fn label(&self) -> String {
        match (self.reset_epoch, &self.reset) {
            (Some(epoch), _) => chrono::DateTime::from_timestamp(epoch, 0)
                .map(|at| at.format("%Y-%m-%dT%H:%MZ").to_string())
                .unwrap_or_else(|| epoch.to_string()),
            (None, Some(text)) => text.clone(),
            (None, None) => "unknown".into(),
        }
    }
    pub fn error(&self) -> String {
        format!("{PREFIX} {}", self.line)
    }
}

/// The usage-limit stop in `text` (a log line or an event message), if it is one.
pub(crate) fn classify(text: &str) -> Option<Limit> {
    let folded = text.replace('\u{2019}', "'");
    if !folded.to_ascii_lowercase().contains(PHRASE) {
        return None;
    }
    let (reset, reset_epoch) = match wall_clock_reset(&folded, pg_worker_core::run::finalize::now())
    {
        Some((stamp, epoch)) => (Some(stamp.to_owned()), epoch),
        None => {
            let displayed = folded
                .split_once("try again at ")
                .and_then(|(_, rest)| rest.split(['.', '"']).next())
                .map(str::trim)
                .filter(|stamp| !stamp.is_empty())
                .map(str::to_owned);
            (displayed, None)
        }
    };
    Some(Limit {
        line: folded.trim().chars().take(300).collect(),
        reset,
        reset_epoch,
    })
}

/// One log line of a failed turn: a plain error line, or an `error` / `turn.failed` event.
/// Agent messages and command output never count, so a writer quoting the text is not a stop.
pub(crate) fn from_log_line(line: &str) -> Option<Limit> {
    match serde_json::from_str::<Value>(line) {
        Err(_) => classify(line),
        Ok(event) => match event["type"].as_str() {
            Some("error") => event["message"].as_str().and_then(classify),
            Some("turn.failed") => event["error"]["message"].as_str().and_then(classify),
            _ => None,
        },
    }
}

/// The stop a writer-turn error carries.
pub(crate) fn from_error(error: &str) -> Option<Limit> {
    error.strip_prefix(PREFIX).and_then(classify)
}

/// Drop the fields a quota stop wrote, before the run is reopened: a resumed run reports its
/// own outcome, never the stop it resumed from.
pub(crate) fn clear(record: &mut Value) {
    if let Some(fields) = record.as_object_mut() {
        for key in ["quota_limited", "quota_record_error"] {
            fields.remove(key);
        }
    }
}

/// Capture Codex's displayed reset and interpret omitted dates against the observation time.
pub(crate) fn wall_clock_reset(text: &str, observed: f64) -> Option<(&str, Option<i64>)> {
    static RESET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"(?i)try again at\s+((?:([a-z]{3})[a-z]*\.?\s+(\d{1,2})(?:st|nd|rd|th)?,?\s+(?:(\d{4})\s+)?)?",
        r"(\d{1,2}:\d{2})\s*([ap]m))\b",
    )).expect("valid Codex reset pattern")
    });
    let capture = RESET.captures(text)?;
    let displayed = capture.get(1)?.as_str();
    let epoch = || {
        let local = Local.timestamp_opt(observed.floor() as i64, 0).single()?;
        let time =
            NaiveTime::parse_from_str(&format!("{} {}", &capture[5], &capture[6]), "%I:%M %p")
                .ok()?;
        let Some(month) = capture.get(2) else {
            let today = local.date_naive().and_time(time);
            let day = if today > local.naive_local() {
                local.date_naive()
            } else {
                local.date_naive().succ_opt()?
            };
            return day
                .and_time(time)
                .and_local_timezone(Local)
                .earliest()
                .map(|at| at.timestamp());
        };
        let year = capture
            .get(4)
            .map_or(Some(local.year()), |year| year.as_str().parse().ok())?;
        let date = NaiveDate::parse_from_str(
            &format!("{} {} {year}", month.as_str(), &capture[3]),
            "%b %d %Y",
        )
        .ok()?;
        let stamp = date
            .and_time(time)
            .and_local_timezone(Local)
            .earliest()?
            .timestamp();
        // An explicit year remains useful in a writer's diagnostic after its window has passed.
        (capture.get(4).is_some() || stamp as f64 > observed).then_some(stamp)
    };
    Some((displayed, epoch()))
}

/// Report a used-up limit of the writer model to the routing state.
pub(crate) fn report(state: &std::path::Path, model: &str, limit: &Limit) -> Result<(), String> {
    let mut argv = vec![
        "quota-result".into(),
        "--model".into(),
        model.into(),
        "--harness".into(),
        "codex".into(),
        "--error".into(),
        "Error: usage limit reached.".into(),
    ];
    if let Some(reset) = limit.reset_epoch {
        argv.extend(["--reset-at".into(), reset.to_string()]);
    }
    match crate::adapter::Adapter(state).run(&argv, std::time::Duration::from_secs(10)) {
        Ok((0, _, _)) => Ok(()),
        Ok((code, _, stderr)) => Err(format!("quota-result exit {code}: {stderr}")),
        Err(_) => Err("quota-result adapter did not run".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MESSAGE: &str =
        "You've hit your usage limit. Upgrade to Pro, or try again at Nov 27th, 2026 8:24 PM.";

    #[test]
    fn usage_limit_message_gives_the_reset_time() {
        let limit = classify(MESSAGE).unwrap();
        assert_eq!(limit.reset.as_deref(), Some("Nov 27th, 2026 8:24 PM"));
        let local = chrono::NaiveDate::from_ymd_opt(2026, 11, 27)
            .unwrap()
            .and_hms_opt(20, 24, 0)
            .unwrap()
            .and_local_timezone(chrono::Local)
            .earliest()
            .unwrap();
        assert_eq!(limit.reset_epoch, Some(local.timestamp()));
        assert!(limit.label().starts_with("2026-11-2"));
    }

    /// Codex can omit either the date or its year from the wall-clock reset.
    #[test]
    fn usage_limit_reset_fills_in_omitted_date_parts() {
        let start = Local.with_ymd_and_hms(2026, 11, 27, 21, 0, 0).unwrap();
        let observe = |message| {
            wall_clock_reset(message, start.timestamp() as f64)
                .unwrap()
                .1
        };
        let tomorrow = Local.with_ymd_and_hms(2026, 11, 28, 20, 24, 0).unwrap();
        assert_eq!(observe("Try again at 8:24 PM."), Some(tomorrow.timestamp()));
        assert_eq!(
            observe("Try again at Nov. 28th, 8:24 PM."),
            Some(tomorrow.timestamp())
        );
        assert_eq!(observe("Try again at November 27th, 8:24 PM."), None);
    }

    #[test]
    fn a_limit_without_a_reset_time_names_it_unknown() {
        let limit = classify("ERROR: You\u{2019}ve hit your usage limit.").unwrap();
        assert_eq!((&limit.reset, limit.reset_epoch), (&None, None));
        assert_eq!(limit.label(), "unknown");
    }

    #[test]
    fn only_error_lines_and_events_are_a_stop() {
        let error = serde_json::json!({"type":"error","message":MESSAGE}).to_string();
        let failed = serde_json::json!({"type":"turn.failed","error":{"message":MESSAGE}});
        let quoted = serde_json::json!({"type":"item.completed",
            "item":{"type":"agent_message","text":MESSAGE}});
        assert!(from_log_line(&error).is_some());
        assert!(from_log_line(&failed.to_string()).is_some());
        assert!(from_log_line(MESSAGE).is_some());
        assert!(from_log_line(&quoted.to_string()).is_none());
        assert!(from_log_line("{\"type\":\"turn.completed\"}").is_none());
        assert!(from_log_line("compiling usage limits").is_none());
    }

    #[test]
    fn the_turn_error_round_trips() {
        let limit = classify(MESSAGE).unwrap();
        assert_eq!(from_error(&limit.error()), Some(limit));
        assert_eq!(from_error("codex failed: exit status: 1"), None);
    }
}
