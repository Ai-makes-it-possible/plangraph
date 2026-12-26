use super::clock::timestamp;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub(super) enum Severity {
    Info,
    Warn,
    Urgent,
}

impl Severity {
    pub(super) fn raise(self) -> Self {
        match self {
            Self::Info => Self::Warn,
            Self::Warn | Self::Urgent => Self::Urgent,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Urgent => "URGENT",
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Signal {
    pub subject: String,
    pub key: Option<String>,
    pub window_count: Option<u64>,
    pub severity: Severity,
    pub summary: String,
    pub evidence: serde_json::Value,
    /// Push this urgent line again, daily or hourly, while the finding is open.
    pub remind: Option<Remind>,
}

/// How a line repeats: daily with or without its cause (the first full one after a partial one goes
/// at once), or every hour.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Remind {
    Full,
    Partial,
    Hourly,
}

/// The last repeated line of one opening of a finding that was handed over.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Told {
    at: i64,
    partial: bool,
}

const REMIND_SECONDS: i64 = 86_400;
const HOURLY_SECONDS: i64 = 3600;
/// How long healthy samples leave a finding open whose line has no receipt.
const HELD_SECONDS: i64 = 86_400;
const RECOVERED: &str = "recovered: ";

impl Told {
    /// Whether this receipt is newer than `kept`: a later line, or the full one of the same
    /// second. Runs that overlap record theirs in either order.
    pub(super) fn newer_than(self, kept: Option<Told>) -> bool {
        kept.is_none_or(|kept| (self.at, !self.partial) > (kept.at, !kept.partial))
    }
}

impl Signal {
    pub(super) fn new(subject: &str, severity: Severity, summary: &str) -> Self {
        Self {
            subject: subject.into(),
            key: None,
            window_count: None,
            severity,
            summary: one_line(summary, 200),
            evidence: serde_json::json!({}),
            remind: None,
        }
    }
}

pub(super) fn one_line(text: &str, max_chars: usize) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max_chars)
        .collect()
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Ack {
    pub by: String,
    pub at: DateTime<Utc>,
    pub item: String,
    pub lesson: Option<String>,
    pub fix_commit: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum State {
    Open,
    Cleared,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct Finding {
    pub schema: u32,
    pub id: String,
    pub check: String,
    pub key: String,
    pub host: String,
    pub to: Vec<String>,
    pub severity: Severity,
    pub state: State,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub count: u64,
    pub reopened: u64,
    pub summary: String,
    pub evidence: serde_json::Value,
    pub suggest: String,
    pub cleared_at: Option<DateTime<Utc>>,
    pub ack: Option<Ack>,
    #[serde(default)]
    pub(super) passes: u32,
    #[serde(default)]
    pub(super) opened_at: i64,
    #[serde(default)]
    pub(super) age_escalated: bool,
    #[serde(default)]
    pub(super) revision: u64,
    #[serde(default)]
    pub(super) probe: Option<String>,
    /// Kept in the finding's own record, so that it cannot outlast or fall behind the finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) told: Option<Told>,
    /// A sending run took up an urgent line that no run has recorded as handed over.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) owed: bool,
    /// When the line that still waits became due; one older than a day is only counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) owed_since: Option<i64>,
    /// What `told` becomes once the line of the last pass has been handed over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) unsent: Option<Told>,
}

impl Finding {
    pub(super) fn new(
        check: &str,
        key: String,
        host: &str,
        to: &[String],
        now: i64,
        signal: Signal,
    ) -> Self {
        let at = timestamp(now);
        let suffix = format!("{:x}", Sha256::digest(key.as_bytes()));
        let id = format!(
            "F-{}-{check}-{}",
            at.format("%Y%m%dT%H%M%SZ"),
            &suffix[..12]
        );
        Self {
            schema: 1,
            id,
            check: check.into(),
            key,
            host: host.into(),
            to: to.to_vec(),
            severity: signal.severity,
            state: State::Open,
            first_seen: at,
            last_seen: at,
            count: signal.window_count.unwrap_or(1),
            reopened: 0,
            summary: signal.summary,
            evidence: signal.evidence,
            suggest: String::new(),
            cleared_at: None,
            ack: None,
            passes: 0,
            opened_at: now,
            age_escalated: false,
            revision: 1,
            probe: None,
            told: None,
            owed: false,
            owed_since: None,
            unsent: None,
        }
    }

    /// Whether this pass sends an urgent line: new urgency, a reopening, or a due reminder.
    /// `opened` says that the finding is new or reopened. A reminder stays due until its line
    /// has been handed over: this only notes in `unsent` what to record then.
    pub(super) fn pushes(
        &mut self,
        previous: Severity,
        opened: bool,
        remind: Option<Remind>,
        now: i64,
    ) -> bool {
        if opened {
            self.told = None;
        }
        let partial = remind == Some(Remind::Partial);
        let every = match remind {
            Some(Remind::Hourly) => HOURLY_SECONDS,
            _ => REMIND_SECONDS,
        };
        let due = remind.is_some()
            && self.ack.is_none()
            && self.told.is_none_or(|told| {
                now.saturating_sub(told.at) >= every || told.partial && !partial
            });
        let again = opened || previous != Severity::Urgent || due || self.still_due();
        let push = self.severity == Severity::Urgent && again;
        if push && (opened || !self.still_due()) {
            self.owed_since = Some(now);
        }
        self.unsent = (push && remind.is_some()).then(|| Told {
            at: now,
            partial: partial && self.told.is_none_or(|told| told.partial),
        });
        push
    }

    /// Since when the line waits for a send; a finding from before this was kept says when it
    /// opened.
    pub(super) fn waiting_since(&self) -> i64 {
        self.owed_since.unwrap_or(self.opened_at)
    }

    /// Whether a line of this finding still waits for its receipt.
    pub(super) fn still_due(&self) -> bool {
        self.owed && self.ack.is_none()
    }

    /// Whether the end of the condition may not close the finding yet: its line is still due.
    pub(super) fn awaits_receipt(&self, now: i64) -> bool {
        let gone = now.saturating_sub(self.last_seen.timestamp());
        self.still_due() && gone < HELD_SECONDS
    }

    /// Say in the line still to be sent that the condition is gone.
    pub(super) fn say_recovered(&mut self) {
        if !self.summary.starts_with(RECOVERED) {
            self.summary = format!("{RECOVERED}{}", self.summary);
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.state == State::Open
    }

    pub(super) fn status(&self) -> &'static str {
        match (self.is_open(), self.ack.is_some(), self.reopened > 0) {
            (false, false, _) => "CLEARED-UNACKED",
            (false, true, _) => "CLEARED",
            (true, _, true) => "REPEAT",
            (true, _, false) => "OPEN",
        }
    }

    pub(super) fn touch(&mut self) {
        self.revision = self.revision.saturating_add(1);
    }
}
