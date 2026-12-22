//! The one evaluator of the per-item feeder start budget. It reads only Keeper journal rows.
use serde::Deserialize;
use serde_json::{json, Value};

pub(super) const STARTS_PER_HOUR: usize = 2;
pub(super) const STOP_AFTER: usize = 3;
/// Delay after the first, second and any later failure in a row, from the recorded outcome.
pub(super) const DELAY_MINUTES: [i64; 3] = [10, 30, 90];
const HOUR: i64 = 3600;

pub(super) const RESERVED: &str = "feeder_reserved";
pub(super) const DISPATCHED: &str = "feeder_dispatched";
pub(super) const SETTLED: &str = "feeder_settled";
pub(super) const STOPPED: &str = "feeder_stopped";
pub(super) const RELEASED: &str = "feeder_released";

#[derive(Clone, Deserialize)]
pub(super) struct Row {
    pub seq: i64,
    pub ts: String,
    pub actor: String,
    pub key: String,
    pub payload: String,
}

/// The work input of an item: its Keeper definition and its spec packet on main.
#[derive(Clone, Default)]
pub(super) struct Input {
    pub tuple: String,
    pub spec: Option<String>,
    /// The commit the packet was read from; a moved ref alone is no new revision.
    pub commit: Option<String>,
}

impl Input {
    /// A missing packet is no new revision.
    fn differs(&self, current: &Input) -> bool {
        self.tuple != current.tuple
            || matches!((&self.spec, &current.spec), (Some(old), Some(new)) if old != new)
    }
}

pub(super) struct Attempt {
    pub id: String,
    pub epoch: u64,
    pub host: String,
    pub actor: String,
    pub dispatched: bool,
    pub outcome: Option<String>,
    pub reason: String,
    input: Input,
    seq: i64,
    at: i64,
    settled_seq: i64,
    settled_at: i64,
}

/// The reservations, named releases and recorded stops of one item.
#[derive(Default)]
pub(super) struct History {
    pub attempts: Vec<Attempt>,
    pub stops: Vec<String>,
    released_seq: i64,
}

pub(super) struct State {
    pub count: usize,
    pub streak: usize,
    pub stopped: Option<String>,
    pub refusal: Option<&'static str>,
    pub next_eligible: Option<i64>,
}

/// Render store seconds in the Keeper's timestamp form.
pub(super) fn iso(seconds: i64) -> Option<String> {
    chrono::DateTime::from_timestamp(seconds, 0)
        .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

impl History {
    /// Fold one item's journal rows, given in sequence order.
    pub fn read(rows: &[Row]) -> std::result::Result<Self, String> {
        let mut history = Self::default();
        for row in rows {
            let payload: Value = serde_json::from_str(&row.payload)
                .map_err(|_| "unreadable feeder journal payload")?;
            let at = chrono::DateTime::parse_from_rfc3339(&row.ts)
                .map_err(|_| "unreadable feeder journal time")?
                .timestamp();
            let id = text(&payload["attempt"]);
            match payload["kind"].as_str().unwrap_or_default() {
                RESERVED => history.attempts.push(Attempt {
                    id,
                    epoch: payload["epoch"].as_u64().unwrap_or_default(),
                    host: text(&payload["host"]),
                    actor: row.actor.clone(),
                    dispatched: false,
                    outcome: None,
                    reason: String::new(),
                    input: Input {
                        tuple: text(&payload["input"]),
                        spec: payload["spec"].as_str().map(str::to_owned),
                        commit: payload["commit"].as_str().map(str::to_owned),
                    },
                    seq: row.seq,
                    at,
                    settled_seq: 0,
                    settled_at: 0,
                }),
                DISPATCHED => {
                    if let Some(attempt) = history.attempt_mut(&id) {
                        attempt.dispatched = true;
                    }
                }
                SETTLED => history.settle(&id, &text(&payload["outcome"]), row.seq, at, &payload),
                STOPPED => history.stops.push(id),
                RELEASED => {
                    history.released_seq = row.seq;
                    history.settle(&id, "released", row.seq, at, &payload);
                }
                _ => (),
            }
        }
        Ok(history)
    }

    fn attempt_mut(&mut self, id: &str) -> Option<&mut Attempt> {
        self.attempts.iter_mut().find(|attempt| attempt.id == id)
    }

    pub fn attempt(&self, id: &str) -> Option<&Attempt> {
        self.attempts.iter().find(|attempt| attempt.id == id)
    }

    /// The packet digest the latest reservation read.
    pub fn last_spec(&self) -> Option<String> {
        self.attempts.last()?.input.spec.clone()
    }

    /// The first outcome of an attempt is final.
    fn settle(&mut self, id: &str, outcome: &str, seq: i64, at: i64, payload: &Value) {
        if let Some(attempt) = self.attempt_mut(id).filter(|a| a.outcome.is_none()) {
            attempt.outcome = Some(outcome.into());
            attempt.reason = text(&payload["reason"]);
            attempt.settled_seq = seq;
            attempt.settled_at = at;
        }
    }

    /// The budget of the item under its current work input.
    pub fn state(&self, current: &Input, now: i64) -> State {
        // A release or a start on another input opens a new streak.
        let boundary = self
            .attempts
            .iter()
            .filter(|attempt| attempt.input.differs(current))
            .map(|attempt| attempt.seq)
            .fold(self.released_seq, i64::max);
        let mut settled: Vec<&Attempt> = self
            .attempts
            .iter()
            .filter(|attempt| attempt.seq > boundary && attempt.outcome.is_some())
            .collect();
        settled.sort_by_key(|attempt| attempt.settled_seq);
        let (mut streak, mut failed_at, mut stopped) = (0, 0, None);
        for attempt in settled {
            match attempt.outcome.as_deref() {
                Some("failure") => {
                    streak += 1;
                    failed_at = attempt.settled_at;
                    if streak == STOP_AFTER {
                        stopped = Some(attempt.id.clone());
                    }
                }
                Some("success") => (streak, stopped) = (0, None),
                _ => (),
            }
        }
        let mut starts: Vec<i64> = self
            .attempts
            .iter()
            .filter(|attempt| attempt.at > now - HOUR && attempt.at <= now)
            .filter(|attempt| attempt.outcome.as_deref() != Some("capacity"))
            .map(|attempt| attempt.at)
            .collect();
        starts.sort_unstable();
        let hour = starts
            .len()
            .checked_sub(STARTS_PER_HOUR)
            .map(|index| starts[index] + HOUR)
            .filter(|until| *until > now);
        let delay = streak
            .checked_sub(1)
            .map(|index| failed_at + DELAY_MINUTES[index.min(DELAY_MINUTES.len() - 1)] * 60)
            .filter(|until| *until > now);
        let (refusal, next_eligible) = if self.attempts.iter().any(|a| a.outcome.is_none()) {
            (Some("feeder_attempt_unresolved"), None)
        } else if stopped.is_some() {
            (Some("feeder_stopped"), None)
        } else if hour.is_some() && hour >= delay {
            (Some("feeder_hour_limit"), hour)
        } else if delay.is_some() {
            (Some("feeder_retry_delay"), delay)
        } else {
            (None, None)
        };
        State {
            count: starts.len(),
            streak,
            stopped,
            refusal,
            next_eligible,
        }
    }

    /// The projection every host and the live gate share.
    pub fn view(&self, state: &State) -> Value {
        let unresolved: Vec<Value> = self
            .attempts
            .iter()
            .filter(|attempt| attempt.outcome.is_none())
            .map(
                |a| json!({"attempt":a.id,"epoch":a.epoch,"host":a.host,"dispatched":a.dispatched}),
            )
            .collect();
        json!({
            "count": state.count,
            "streak": state.streak,
            "stopped": state.stopped,
            "eligible": state.refusal.is_none(),
            "reason": state.refusal,
            "next_eligible": state.next_eligible.and_then(iso),
            "unresolved": unresolved,
        })
    }
}

/// The settings every response carries, so all hosts preview the same limits.
pub(super) fn limits() -> Value {
    json!({"starts_per_hour":STARTS_PER_HOUR,"stop_after":STOP_AFTER,"delay_minutes":DELAY_MINUTES})
}
