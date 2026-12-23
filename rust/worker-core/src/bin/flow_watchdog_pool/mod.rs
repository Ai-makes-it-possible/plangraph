//! A quota pool that is used below its pace while reviews wait is one alert. With
//! `PLANGRAPH_POOL_START` set, the same condition hands one pool-fill event to that program.
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;

/// A block older than this says nothing about the pool now.
const MAX_AGE_S: u64 = 900;
/// Used share below this part of the pace share leaves quota that will expire unused.
const BELOW_PACE: f64 = 0.70;

#[derive(Deserialize)]
pub(super) struct Block {
    observed_at: u64,
    waiting_reviews: u64,
    windows: Vec<Window>,
}

#[derive(Deserialize)]
struct Window {
    pool: String,
    window: String,
    used_pct: Option<f64>,
    pace_pct: Option<f64>,
}

impl Window {
    fn key(&self) -> String {
        format!("pool-use pool={:?} window={:?}", self.pool, self.window)
    }
}

/// One watchdog tick: the findings of the snapshot's block at this time.
pub(super) struct Tick<'a> {
    block: Option<&'a Block>,
    now: u64,
    pub findings: Vec<Finding>,
}

impl<'a> Tick<'a> {
    /// `block` is `None` when the snapshot is invalid or carries no pool block.
    pub(super) fn new(block: Option<&'a Block>) -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let findings = block.map_or_else(Vec::new, |block| block.findings(now));
        Self {
            block,
            now,
            findings,
        }
    }

    /// An active alert stays while this tick has no reading of its window.
    pub(super) fn retains(&self, line: &str) -> bool {
        line.starts_with("pool-use ")
            && self.block.is_none_or(|block| block.retains(line, self.now))
    }
}

pub(super) struct Finding {
    pub key: String,
    pub message: String,
    event: Value,
}

impl Block {
    fn current(&self, now: u64) -> bool {
        self.observed_at <= now && now - self.observed_at <= MAX_AGE_S
    }

    /// The windows below their pace while reviews wait; unknown numbers are never low.
    fn findings(&self, now: u64) -> Vec<Finding> {
        if !self.current(now) || self.waiting_reviews == 0 {
            return Vec::new();
        }
        self.windows
            .iter()
            .filter_map(|w| {
                let (used, pace) = (w.used_pct?, w.pace_pct?);
                (used < BELOW_PACE * pace).then(|| Finding {
                    key: w.key(),
                    message: format!(
                        "pool {} window {} is {used:.0}% used against a pace of {pace:.0}% while {} reviews wait",
                        w.pool, w.window, self.waiting_reviews
                    ),
                    event: json!({"kind":"pool-fill","pool":w.pool,"window":w.window,
                        "used_pct":used,"pace_pct":pace,"waiting_reviews":self.waiting_reviews}),
                })
            })
            .collect()
    }

    fn retains(&self, line: &str, now: u64) -> bool {
        !self.current(now)
            || !self
                .windows
                .iter()
                .any(|w| w.key() == line && w.used_pct.is_some() && w.pace_pct.is_some())
    }
}

/// Offer each active finding to the start program until it accepts it once. `active` holds the
/// alert keys of this tick; a key that recovered may start again later.
pub(super) fn start(
    dir: &Path,
    findings: &[Finding],
    active: &str,
    deliver: impl Fn(&str) -> bool,
) -> std::io::Result<()> {
    let path = dir.join("pool-started");
    let stored = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    let mut started: Vec<&str> = stored
        .lines()
        .filter(|key| active.lines().any(|line| line == *key))
        .collect();
    for finding in findings {
        if !started.contains(&finding.key.as_str()) && deliver(&finding.event.to_string()) {
            started.push(&finding.key);
        }
    }
    let next = started.join("\n");
    if next != stored {
        super::atomic(&path, &next)?;
    }
    Ok(())
}
