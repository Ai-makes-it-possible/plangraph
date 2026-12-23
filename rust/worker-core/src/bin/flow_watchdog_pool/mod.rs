//! A quota pool that is used below its pace while reviews wait is one alert. With
//! `PLANGRAPH_POOL_START` set, the same condition hands one pool-fill event to that program.
use pg_worker_core::host_command;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{Seek, Write};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

/// A block older than this says nothing about the pool now.
const MAX_AGE_S: u64 = 900;
/// Used share below this part of the pace share leaves quota that will expire unused.
const BELOW_PACE: f64 = 0.70;
/// A start program that runs longer is stopped, so it cannot hold up the next tick.
const START_LIMIT: Duration = Duration::from_secs(120);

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
    reset_at: Option<f64>,
}

impl Window {
    /// Used and pace share, unknown without a reset time that still lies ahead.
    fn reading(&self, now: u64) -> Option<(f64, f64)> {
        let open = self.reset_at.is_some_and(|at| at > now as f64);
        self.used_pct.zip(self.pace_pct).filter(|_| open)
    }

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
        let now = unix_now();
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

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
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

    /// Every window that constrains the pool has a reading.
    fn known(&self, pool: &str, now: u64) -> bool {
        self.windows
            .iter()
            .filter(|w| w.pool == pool)
            .all(|w| w.reading(now).is_some())
    }

    /// The windows below their pace while reviews wait. A pool with an unknown or used-up window
    /// has no quota to fill.
    fn findings(&self, now: u64) -> Vec<Finding> {
        if !self.current(now) || self.waiting_reviews == 0 {
            return Vec::new();
        }
        let used_up = |pool: &str| {
            self.windows
                .iter()
                .any(|w| w.pool == pool && w.used_pct.is_some_and(|used| used >= 100.0))
        };
        self.windows
            .iter()
            .filter(|w| self.known(&w.pool, now) && !used_up(&w.pool))
            .filter_map(|w| {
                let (used, pace) = w.reading(now)?;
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
                .any(|w| w.key() == line && self.known(&w.pool, now))
    }
}

/// Hand one event to the `PLANGRAPH_POOL_START` program; true when it accepts it in time.
pub(super) fn offer(event: &str) -> bool {
    let run = || -> Result<bool, Box<dyn std::error::Error>> {
        let Ok(value) = std::env::var("PLANGRAPH_POOL_START") else {
            return Ok(false);
        };
        let argv: Vec<String> = serde_json::from_str(&value)?;
        let (program, args) = argv.split_first().ok_or("empty delivery argv")?;
        let mut input = tempfile::tempfile()?;
        input.write_all(event.as_bytes())?;
        input.rewind()?;
        let status = host_command::status_until(
            Command::new(program).args(args).stdin(input),
            Instant::now() + START_LIMIT,
        )?;
        Ok(status.success())
    };
    run().unwrap_or(false)
}

/// Offer each active finding to the start program until it accepts it once. `active` holds the
/// alert keys of this tick; a key that recovered may start again later. The alert deliveries and
/// earlier offers take time, so each finding must still hold when its own offer is made.
pub(super) fn start(
    dir: &Path,
    tick: &Tick,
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
    let holds = |key: &str| {
        tick.block
            .is_some_and(|block| block.findings(unix_now()).iter().any(|f| f.key == key))
    };
    for finding in &tick.findings {
        if !started.contains(&finding.key.as_str())
            && holds(&finding.key)
            && deliver(&finding.event.to_string())
        {
            started.push(&finding.key);
        }
    }
    let next = started.join("\n");
    if next != stored {
        super::atomic(&path, &next)?;
    }
    Ok(())
}
