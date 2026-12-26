use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const BUILTIN: &str = concat!(
    include_str!("checks.toml"),
    include_str!("checks-keeper.toml"),
    include_str!("host_checks.toml"),
    include_str!("timers.toml")
);
pub(super) const RETIRED_ALPHA: &[&str] = &["alpha.intake", "landing.train-age"];
pub(super) const RUNNER_PERIOD: i64 = 60;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Check {
    pub id: String,
    pub signal: String,
    #[serde(rename = "algorithm")]
    _algorithm: Algorithm,
    pub period: i64,
    pub hosts: Vec<String>,
    pub dedup: String,
    pub to: Vec<String>,
    #[serde(default = "clear_default")]
    pub clear_after: u32,
    #[serde(default)]
    pub limit: i64,
    #[serde(default)]
    pub urgent: i64,
}

fn clear_default() -> u32 {
    3
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Algorithm {
    Threshold,
    Rate,
    Absence,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    pub check: Vec<Check>,
    #[serde(default)]
    pub expected_roles: Vec<String>,
    #[serde(default)]
    timer: Vec<Timer>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Timer {
    unit: String,
    period: i64,
    checks: Vec<String>,
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        let mut ids = BTreeSet::new();
        for row in &config.check {
            if !valid_id(&row.id)
                || !ids.insert(row.id.as_str())
                || row.signal.is_empty()
                || row.dedup.is_empty()
                || row.period < 0
                || row.clear_after == 0
                || row.hosts.is_empty()
                || row.to.is_empty()
                || !row.to.iter().chain(&row.hosts).all(|name| valid_id(name))
            {
                return Err(format!("invalid or duplicate check row {}", row.id));
            }
        }
        let mut units = BTreeSet::new();
        for timer in &config.timer {
            if !valid_id(&timer.unit)
                || timer.period <= 0
                || !units.insert(&timer.unit)
                || timer
                    .checks
                    .iter()
                    .map(String::as_str)
                    .collect::<BTreeSet<_>>()
                    != BTreeSet::from(["timer.failed", "timer.late"])
            {
                return Err(format!("invalid or duplicate timer row {}", timer.unit));
            }
        }
        Ok(config)
    }

    /// Return the expected cadence for each monitored systemd timer.
    pub fn timer_periods(&self) -> BTreeMap<&str, i64> {
        self.timer
            .iter()
            .map(|timer| (timer.unit.as_str(), timer.period))
            .collect()
    }
}

pub(super) fn valid_id(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "." | "..")
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.@".contains(&c))
}

impl Check {
    pub fn applies(&self, roles: &BTreeSet<String>) -> bool {
        self.hosts
            .iter()
            .any(|role| role == "all" || roles.contains(role))
    }

    pub fn meta_blind() -> Self {
        Self {
            id: "oversight.blind".into(),
            signal: "evaluator failure".into(),
            _algorithm: Algorithm::Absence,
            period: 0,
            hosts: vec!["all".into()],
            dedup: "oversight.blind:<check>:<host>".into(),
            to: vec!["overseer".into()],
            clear_after: clear_default(),
            limit: 0,
            urgent: 3,
        }
    }

    #[cfg(test)]
    pub fn test(id: &str, period: i64) -> Self {
        Self {
            id: id.into(),
            signal: "fixture".into(),
            _algorithm: Algorithm::Threshold,
            period,
            hosts: vec!["all".into()],
            dedup: id.into(),
            to: vec!["overseer".into()],
            clear_after: clear_default(),
            limit: 0,
            urgent: 0,
        }
    }
}

#[cfg(test)]
#[test]
fn checks_toml_matches_registry() {
    use super::checks::{CHECK_IDS, META_IDS};
    let config = Config::parse(BUILTIN).unwrap();
    let actual: BTreeSet<_> = config.check.iter().map(|row| row.id.as_str()).collect();
    let expected: BTreeSet<_> = CHECK_IDS
        .iter()
        .chain(META_IDS)
        .copied()
        .filter(|id| !RETIRED_ALPHA.contains(id))
        .collect();
    assert_eq!(actual, expected);
    for row in config.check {
        assert_eq!(
            row.period == 0,
            META_IDS.contains(&row.id.as_str()),
            "{}",
            row.id
        );
        assert!(row.dedup.starts_with(&row.id), "{}", row.id);
    }
}

#[cfg(test)]
#[test]
fn ci_variables_are_checked_on_the_keeper_oversight_beat() {
    let config = Config::parse(BUILTIN).unwrap();
    let check = config.check.iter().find(|row| row.id == "ci.variables");
    let check = check.expect("repository variables must have a scheduled check");
    assert_eq!(check.period, 1800);
    assert!(check.applies(&BTreeSet::from(["keeper".into()])));
    assert!(check.to.iter().any(|role| role == "overseer"));
}

/// The shipped schedule covers the regular oversight checks as well as later additions.
#[cfg(test)]
#[test]
fn regular_oversight_schedule_is_complete() {
    let config = Config::parse(BUILTIN).unwrap();
    let scheduled: BTreeSet<_> = config.check.iter().map(|row| row.id.as_str()).collect();
    let required = BTreeSet::from([
        "feeder.error",
        "feeder.refusal",
        "feeder.stuck",
        "feeder.silent",
        "hold.unowned",
        "timer.failed",
        "timer.late",
        "timer.noisy",
        "units.failed",
        "disk.free",
        "disk.growth",
        "session.silent",
        "session.expected",
        "session.ctx",
        "bus.unanswered",
        "bus.spool",
        "ci.main-red",
        "integration.unproven",
        "quota.runway",
        "keeper.health",
        "oversight.blind",
        "oversight.stale",
    ]);
    let missing: Vec<_> = required.difference(&scheduled).collect();
    assert!(missing.is_empty(), "missing regular checks: {missing:?}");
}

/// The shipped alarm configuration refers to the logical site overseer.
#[cfg(test)]
#[test]
fn shipped_checks_only_address_the_site_overseer() {
    let config = Config::parse(BUILTIN).unwrap();
    assert_eq!(config.expected_roles, ["overseer"]);
    for check in config.check {
        assert_eq!(check.to, ["overseer"], "{}", check.id);
    }
}
