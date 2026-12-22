//! The watcher behind `pg-spawnd host owner-cpu`: apply the presence state to the account's
//! threads, publish the budget and keep the record that ends observe mode.
use crate::cpu_budget::{unix_now, Budget, Clock, Machine, State, PRESENT_CORES};
use crate::cpu_sweep::{budget_set, parse_cpu_list, sweep, Affinity, CpuSet, Report, Rule};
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

fn read_record(paths: &Paths) -> Record {
    fs::read(&paths.record)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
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

    fn publish(&self, online: &CpuSet, machine: &Machine) -> Result<(), String> {
        let path = &self.paths.budget;
        Budget {
            cores: budget_set(online, machine.cores()).len(),
            present_cores: budget_set(online, PRESENT_CORES).len(),
            state: machine.state(),
            idle_s: machine.idle_s(),
            reason: machine.reason().to_owned(),
            at: unix_now(),
        }
        .write(path)
        .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Give every thread all online CPUs and withdraw the budget file.
    pub fn release(&mut self) -> Result<String, String> {
        let online = self.online()?;
        let report = self.sweep(&Rule::Release(&online))?;
        match fs::remove_file(&self.paths.budget) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", self.paths.budget.display())),
        }
        Ok(summary("release", &report))
    }

    /// Narrow to the present budget after the enforcing watcher stopped.
    pub fn failsafe(&mut self, mode: Mode) -> Result<String, String> {
        if mode != Mode::Enforce {
            return Ok(format!(
                "owner-cpu failsafe status=skipped mode={}",
                mode.name()
            ));
        }
        let online = self.online()?;
        let budget = budget_set(&online, PRESENT_CORES);
        let mut present = Machine::default();
        present.narrow("failsafe");
        self.publish(&online, &present)?;
        let report = self.sweep(&Rule::Limit {
            budget: &budget,
            previous: None,
        })?;
        Ok(summary("failsafe", &report))
    }
}

fn summary(action: &str, report: &Report) -> String {
    let mut line = format!(
        "owner-cpu {action} threads={} changed={} failed={}",
        report.threads, report.changed, report.failed
    );
    if let Some(error) = &report.first_error {
        line.push_str(&format!(" first_error={error:?}"));
    }
    line
}

/// What the recorded evidence says, as one JSON line.
pub fn status(paths: &Paths) -> String {
    let record = read_record(paths);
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
    /// The budget in force and the last different one.
    applied: Option<CpuSet>,
    previous: Option<CpuSet>,
    failed: usize,
}

impl<A: Affinity> Watcher<A> {
    /// Outside enforce, masks left by an enforcing watcher are released first.
    pub fn start(mode: Mode, mut account: Account<A>) -> Result<(Self, Vec<String>), String> {
        let mut lines = vec![format!("owner-cpu watch mode={}", mode.name())];
        if mode != Mode::Enforce && account.paths.budget.exists() {
            lines.push(account.release()?);
        }
        let mut record = if mode == Mode::Off {
            Record::default()
        } else {
            read_record(&account.paths)
        };
        record.mode = mode.name().into();
        record.away_seen = false;
        let watcher = Self {
            observed: Duration::from_secs(record.observed_s),
            account,
            mode,
            machine: Machine::default(),
            record,
            last_step: None,
            last_sweep: None,
            applied: None,
            previous: None,
            failed: 0,
        };
        watcher.save()?;
        Ok((watcher, lines))
    }

    pub fn record(&self) -> &Record {
        &self.record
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
        if self.mode == Mode::Observe {
            if let Some(last) = self.last_step.filter(|_| !step.restart_probe) {
                self.observed += now.mono.saturating_sub(last);
            }
            self.record.observed_s = self.observed.as_secs();
            if changed || !samples.is_empty() {
                self.save()?;
            }
        }
        self.last_step = Some(now.mono);
        let due = self
            .last_sweep
            .is_none_or(|last| now.mono.saturating_sub(last) >= SWEEP_EVERY);
        if self.mode == Mode::Enforce && (changed || due) {
            self.last_sweep = Some(now.mono);
            self.enforce(changed, &mut step.lines)?;
        }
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
                self.record.valid += 1;
                if self.mode == Mode::Observe {
                    lines.push(format!(
                        "owner-cpu observe idle_s={idle_s} state={}",
                        self.machine.state().name()
                    ));
                }
            }
            Err(reason) => {
                self.record.invalid += 1;
                self.record.last_reason = reason.clone();
                lines.push(format!("owner-cpu probe invalid reason={reason:?}"));
            }
        }
    }

    /// The budget file goes first, so a mask never exists without it.
    fn enforce(&mut self, changed: bool, lines: &mut Vec<String>) -> Result<(), String> {
        let online = self.account.online()?;
        self.account.publish(&online, &self.machine)?;
        let budget = budget_set(&online, self.machine.cores());
        if self.applied.as_ref() != Some(&budget) {
            self.previous = self.applied.replace(budget.clone());
        }
        let report = self.account.sweep(&Rule::Limit {
            budget: &budget,
            previous: self.previous.as_ref(),
        })?;
        if changed || report.failed != self.failed {
            lines.push(summary("sweep", &report));
        }
        self.failed = report.failed;
        Ok(())
    }

    fn save(&self) -> Result<(), String> {
        let mut record = self.record.clone();
        record.at = unix_now();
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
