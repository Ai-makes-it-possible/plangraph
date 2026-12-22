//! The watcher behind `pg-spawnd host owner-cpu`: apply the presence state to the account's
//! threads, publish the budget and keep the record that ends observe mode.
use crate::cargo_pool::unix_secs;
use crate::cpu_budget::{
    boot_secs, Budget, Clock, Machine, State, Writer, AWAY_CORES, PRESENT_CORES,
};
use crate::cpu_sweep::{budget_set, parse_cpu_list, sweep, Affinity, CpuSet, Pins, Report, Rule};
use crate::run::record_io::atomic_write_private;
use serde::{Deserialize, Serialize};
use std::{fs, io, path::PathBuf, time::Duration};

pub const MODE_ENV: &str = "PG_OWNER_CPU";
const SWEEP_EVERY: Duration = Duration::from_secs(2);
/// Observed seconds that are enough after one full AWAY round trip, and without one.
const OBSERVE_WITH_ROUND_TRIP: u64 = 3 * 3600;
const OBSERVE_WITHOUT: u64 = 24 * 3600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Observe,
    Enforce,
    Off,
}

impl Mode {
    /// The mode named by `PG_OWNER_CPU`; unset means observe.
    pub fn parse(value: Option<&str>) -> Result<Self, String> {
        match value.map(str::trim) {
            None | Some("" | "observe") => Ok(Mode::Observe),
            Some("enforce") => Ok(Mode::Enforce),
            Some("off") => Ok(Mode::Off),
            Some(other) => Err(format!(
                "{MODE_ENV} must be observe, enforce or off, not {other:?}"
            )),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Mode::Observe => "observe",
            Mode::Enforce => "enforce",
            Mode::Off => "off",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Paths {
    /// The published budget, in the account's runtime directory.
    pub budget: PathBuf,
    /// The watcher's mode and observe evidence, kept across restarts.
    pub record: PathBuf,
    pub proc: PathBuf,
    /// The kernel's list of online CPUs.
    pub online: PathBuf,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub mode: String,
    /// Seconds the observing watcher actually ran.
    pub observed_s: u64,
    pub valid: u64,
    pub invalid: u64,
    /// A valid sample moved to AWAY and no later event has ended that stay.
    pub away_seen: bool,
    /// A valid sample moved to AWAY and a later one moved back.
    pub round_trip: bool,
    pub last_reason: String,
    pub at: u64,
}

impl Record {
    /// Whether observe mode has shown enough for the operator to switch to enforce.
    pub fn condition_met(&self) -> bool {
        (self.round_trip && self.observed_s >= OBSERVE_WITH_ROUND_TRIP)
            || (self.valid > 0 && self.observed_s >= OBSERVE_WITHOUT)
    }
}

/// The kept record; an absent one is empty, any other failure is named.
fn read_record(paths: &Paths) -> Result<Record, String> {
    let path = &paths.record;
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Record::default()),
        Err(error) => Err(error),
    }
    .map_err(|e| format!("{}: {e}", path.display()))
}

/// One account's threads and the files that describe their limit.
pub struct Account<A> {
    pub paths: Paths,
    pub uid: u32,
    pub affinity: A,
}

impl<A: Affinity> Account<A> {
    fn online(&self) -> Result<CpuSet, String> {
        let path = &self.paths.online;
        let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        parse_cpu_list(&text)
            .filter(|cpus| !cpus.is_empty())
            .ok_or_else(|| format!("{}: no CPU list in {text:?}", path.display()))
    }

    fn sweep(&mut self, rule: &Rule<'_>) -> Result<Report, String> {
        sweep(&self.paths.proc, self.uid, rule, &mut self.affinity)
            .map_err(|e| format!("{}: {e}", self.paths.proc.display()))
    }

    /// Keep every thread inside the present budget. Every doubt ends here, so this reads no
    /// mode, record, budget file or probe.
    pub fn narrow(&mut self) -> Result<Report, String> {
        let present = budget_set(&self.online()?, PRESENT_CORES);
        self.sweep(&Rule::Narrow(&present))
    }

    fn publish(&self, online: &CpuSet, machine: &Machine) -> Result<(), String> {
        let path = &self.paths.budget;
        Budget {
            cores: budget_set(online, machine.cores()).len(),
            present_cores: budget_set(online, PRESENT_CORES).len(),
            state: machine.state(),
            idle_s: machine.idle_s(),
            reason: machine.reason().to_owned(),
            at: boot_secs(),
            writer: Writer::this_process(),
        }
        .write(path)
        .map_err(|e| format!("{}: {e}", path.display()))
    }

    fn withdraw(&self) -> Result<(), String> {
        match fs::remove_file(&self.paths.budget) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                Err(format!("{}: {error}", self.paths.budget.display()))
            }
            _ => Ok(()),
        }
    }

    /// Give every thread all online CPUs and withdraw the budget file, which stays while any
    /// thread is left behind.
    pub fn release(&mut self) -> Result<String, String> {
        let online = self.online()?;
        let line = self.sweep(&Rule::Release(&online))?.outcome("release")?;
        self.withdraw()?;
        Ok(line)
    }

    /// Narrow after the watcher stopped, whatever mode it ran in.
    pub fn failsafe(&mut self) -> Result<String, String> {
        self.narrow()?.outcome("failsafe")
    }
}

/// What the recorded evidence says, as one JSON line.
pub fn status(paths: &Paths) -> String {
    let record = read_record(paths).unwrap_or_default();
    let budget: Option<serde_json::Value> = fs::read(&paths.budget)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    serde_json::json!({
        "condition_met": record.condition_met(),
        "record": record,
        "budget": budget,
    })
    .to_string()
}

#[derive(Debug, Default)]
pub struct Step {
    pub lines: Vec<String>,
    /// The clock jumped: the probe's buffered samples are old.
    pub restart_probe: bool,
}

pub struct Watcher<A> {
    pub account: Account<A>,
    mode: Mode,
    machine: Machine,
    record: Record,
    observed: Duration,
    last_step: Option<Duration>,
    last_sweep: Option<Duration>,
    pins: Pins,
    /// Threads the last sweep could not change.
    failed: usize,
}

impl<A: Affinity> Watcher<A> {
    /// Narrow first, then read the mode: an unknown mode or a bad record leaves the account
    /// narrow. `off` then releases; `observe` publishes no budget and never widens. `lines`
    /// holds what was done, also when the start fails.
    pub fn start(
        mode: Result<Mode, String>,
        mut account: Account<A>,
        lines: &mut Vec<String>,
    ) -> Result<Self, String> {
        let report = account.narrow()?;
        lines.push(report.outcome("start")?);
        let mode = mode?;
        lines.push(format!("owner-cpu watch mode={}", mode.name()));
        match mode {
            Mode::Off => lines.push(account.release()?),
            Mode::Observe => account.withdraw()?,
            Mode::Enforce => {}
        }
        let mut record = match read_record(&account.paths) {
            Ok(record) if mode != Mode::Off => record,
            Ok(_) => Record::default(),
            Err(error) => {
                lines.push(format!("owner-cpu record ignored: {error}"));
                Record::default()
            }
        };
        record.mode = mode.name().into();
        record.away_seen = false;
        let mut watcher = Self {
            observed: Duration::from_secs(record.observed_s),
            account,
            mode,
            machine: Machine::default(),
            record,
            last_step: None,
            last_sweep: None,
            pins: Pins::new(),
            failed: 0,
        };
        let online = watcher.account.online()?;
        watcher.remember_pins(&online, &report);
        watcher.save()?;
        Ok(watcher)
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    /// Whether the last sweep changed every thread it had to.
    pub fn complete(&self) -> bool {
        self.failed == 0
    }

    /// Advance to `now` with the probe's new samples.
    pub fn step(&mut self, now: Clock, samples: &[Result<u64, String>]) -> Result<Step, String> {
        let mut step = Step::default();
        if self.mode == Mode::Off {
            return Ok(step);
        }
        let before = self.machine.state();
        step.restart_probe = self.machine.tick(now);
        if self.machine.state() != before {
            self.record.away_seen = false;
        }
        if step.restart_probe {
            step.lines
                .push("owner-cpu clock jump: restarting the probe".into());
        }
        let samples = if step.restart_probe { &[] } else { samples };
        for sample in samples {
            self.apply(now, sample, &mut step.lines);
        }
        let changed = self.machine.state() != before;
        if changed {
            step.lines.push(format!(
                "owner-cpu state={} cores={} reason={:?} idle_s={}",
                self.machine.state().name(),
                self.machine.cores(),
                self.machine.reason(),
                idle(self.machine.idle_s()),
            ));
        }
        let doubt = step.restart_probe || samples.iter().any(Result::is_err);
        let due = self
            .last_sweep
            .is_none_or(|last| now.mono.saturating_sub(last) >= SWEEP_EVERY);
        // Observe sweeps only on a doubt, or to retry what a sweep left wide.
        let periodic = due && (self.mode == Mode::Enforce || self.failed > 0);
        if doubt || changed || periodic {
            self.last_sweep = Some(now.mono);
            self.apply_budget(changed, &mut step.lines)?;
        }
        if self.mode == Mode::Observe {
            if let Some(last) = self.last_step.filter(|_| !step.restart_probe) {
                self.observed = self.observed.saturating_add(now.mono.saturating_sub(last));
            }
            self.record.observed_s = self.observed.as_secs();
            if changed || !samples.is_empty() {
                self.save()?;
            }
        }
        self.last_step = Some(now.mono);
        Ok(step)
    }

    fn apply(&mut self, now: Clock, sample: &Result<u64, String>, lines: &mut Vec<String>) {
        let was = self.machine.state();
        self.machine.sample(now, sample);
        match (was, self.machine.state()) {
            (State::Present, State::Away) => self.record.away_seen = true,
            (State::Away, State::Present) => {
                self.record.round_trip |= sample.is_ok() && self.record.away_seen;
                self.record.away_seen = false;
            }
            _ => {}
        }
        match sample {
            Ok(idle_s) => {
                self.record.valid = self.record.valid.saturating_add(1);
                if self.mode == Mode::Observe {
                    lines.push(format!(
                        "owner-cpu observe idle_s={idle_s} state={}",
                        self.machine.state().name()
                    ));
                }
            }
            Err(reason) => {
                self.record.invalid = self.record.invalid.saturating_add(1);
                self.record.last_reason = reason.clone();
                lines.push(format!("owner-cpu probe invalid reason={reason:?}"));
            }
        }
    }

    /// Narrowing goes before the budget file and widening after it, so no file failure can
    /// keep a mask wide and no mask is widened without its file.
    fn apply_budget(&mut self, changed: bool, lines: &mut Vec<String>) -> Result<(), String> {
        let online = self.account.online()?;
        let enforce = self.mode == Mode::Enforce;
        let report = if enforce && self.machine.state() == State::Away {
            self.account.publish(&online, &self.machine)?;
            self.account.sweep(&Rule::Widen {
                budget: &budget_set(&online, AWAY_CORES),
                previous: &budget_set(&online, PRESENT_CORES),
                pins: &self.pins,
            })?
        } else {
            let report = self.account.narrow()?;
            self.remember_pins(&online, &report);
            if enforce {
                self.account.publish(&online, &self.machine)?;
            }
            report
        };
        if changed || report.failed.len() != self.failed {
            lines.push(report.outcome("sweep").unwrap_or_else(|misses| misses));
        }
        self.failed = report.failed.len();
        Ok(())
    }

    /// A mask that did not span the away budget was someone's own restriction.
    fn remember_pins(&mut self, online: &CpuSet, report: &Report) {
        let away = budget_set(online, AWAY_CORES);
        for (tid, before) in &report.changed {
            if before.is_superset(&away) {
                self.pins.remove(tid);
            } else {
                self.pins.insert(*tid, before.clone());
            }
        }
    }

    fn save(&self) -> Result<(), String> {
        let mut record = self.record.clone();
        record.at = unix_secs();
        let path = &self.account.paths.record;
        serde_json::to_vec(&record)
            .map_err(io::Error::other)
            .and_then(|bytes| atomic_write_private(path, &bytes))
            .map_err(|e| format!("{}: {e}", path.display()))
    }
}

fn idle(idle_s: Option<u64>) -> String {
    idle_s.map_or_else(|| "unknown".into(), |idle| idle.to_string())
}

#[cfg(test)]
#[path = "cpu_watch_tests.rs"]
mod tests;
