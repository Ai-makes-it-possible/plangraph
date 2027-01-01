use super::config::{Check, Config, RUNNER_PERIOD};
use super::finding::{Severity, Signal};
use super::probe::Probe;
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

mod alpha;
pub(super) mod always_failing;
mod backup;
#[cfg(all(test, unix))]
mod backup_tests;
mod bus;
#[cfg(test)]
mod bus_tests;
mod cargo_cache;
mod cargo_queue;
#[cfg(test)]
mod cargo_queue_tests;
mod ci_variables;
mod ci_waiting;
#[cfg(test)]
mod ci_waiting_tests;
mod disk;
mod disk_builds_held;
mod disk_refusals;
#[cfg(test)]
mod disk_tests;
mod disk_used;
mod feeder;
use feeder::known_absences as feeder_error_absences;
mod feeder_notice;
mod feeder_pick_store;
#[cfg(test)]
mod feeder_schedule_tests;
pub(super) mod feeder_shadow;
#[cfg(test)]
mod feeder_tests;
mod fleet_projection;
pub(super) mod friction;
mod host_fleet_share;
mod host_load;
mod install_current;
mod item_review;
mod keeper;
mod keeper_routes;
#[cfg(test)]
mod keeper_tests;
mod land_queue;
#[cfg(test)]
mod land_queue_tests;
mod memory;
mod merged_open;
#[cfg(test)]
mod merged_open_tests;
mod operational;
mod quota;
#[cfg(test)]
mod quota_tests;
pub(crate) mod ready;
mod repo;
#[cfg(test)]
mod repo_tests;
mod retirement;
pub(super) mod run_failures;
mod run_priority;
mod sessions;
#[cfg(test)]
mod sessions_tests;
pub(super) mod sessions_waiting;
#[cfg(test)]
mod sessions_waiting_tests;
mod telemetry;
pub(super) mod units;
#[cfg(test)]
mod units_tests;
mod waiting;
mod wsl_interop;
pub(super) use alpha::ID as ALPHA_ID;
pub(super) use host_load::ID as HOST_LOAD_ID;

pub(super) const CHECK_IDS: &[&str] = &[
    "feeder.error",
    feeder_notice::ID,
    "feeder.refusal",
    "feeder.stuck",
    "feeder.silent",
    feeder_shadow::ID,
    "hold.unowned",
    "timer.failed",
    "timer.late",
    "timer.noisy",
    "units.failed",
    units::service_failed::ID,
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
    keeper_routes::ID,
    fleet_projection::ID,
    "oversight.stale",
    "oversight.unit",
    units::keeper_runner::ID,
    operational::TRAIN_AGE,
    operational::HAND_CUT,
    operational::WRITER_EARLY,
    operational::REVIEW_HOLD,
    operational::CI_PRESSURE,
    operational::CLOSE_AGE,
    run_failures::ID,
    friction::ID,
    ready::ID,
    cargo_queue::ID,
    cargo_cache::ID,
    memory::ID,
    host_load::ID,
    host_fleet_share::ID,
    wsl_interop::ID,
    ci_variables::ID,
    alpha::ID,
    retirement::ID,
    backup::ID,
    run_priority::ID,
    item_review::ID,
    waiting::ID,
    always_failing::ID,
    disk_refusals::ID,
    install_current::ID,
    disk_used::ID,
    disk_builds_held::ID,
    land_queue::ID,
    ci_waiting::ID,
    merged_open::ID,
    sessions_waiting::ID,
    telemetry::ID,
];
#[cfg(test)]
pub(super) const META_IDS: &[&str] = &["oversight.blind"];

const HEARTBEAT_MAX_AGE: i64 = 3 * RUNNER_PERIOD;

pub(super) fn heartbeat_is_stale(age: Option<i64>) -> bool {
    age.is_none_or(|age| !(0..=HEARTBEAT_MAX_AGE).contains(&age))
}

pub(super) struct Context<'a> {
    pub check: &'a Check,
    pub config: &'a Config,
    pub probe: &'a dyn Probe,
    pub env: &'a BTreeMap<String, String>,
    pub home: &'a Path,
    pub host: &'a str,
    pub roles: &'a std::collections::BTreeSet<String>,
    pub prior: Value,
    pub now: i64,
    pub heartbeat_age: Option<i64>,
}

impl Context<'_> {
    /// The names this computer's host registry knows.
    fn known_names(&self) -> Result<crate::feeder::KnownNames, String> {
        let config = crate::paths::config_from_env(self.home, self.env);
        crate::feeder::known_names(&config.join("hosts.json"))
    }
}

pub(super) struct Observation {
    pub signals: Vec<Signal>,
    pub data: Value,
    pub complete: bool,
    pub blind: Option<String>,
}

/// Run the registered evaluator for the check in the supplied context.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    match ctx.check.id.as_str() {
        friction::ID => friction::evaluate(ctx),
        telemetry::ID => telemetry::evaluate(ctx),
        run_failures::ID => run_failures::evaluate(ctx),
        ready::ID => ready::evaluate(ctx),
        cargo_queue::ID => cargo_queue::evaluate(ctx),
        cargo_cache::ID => cargo_cache::evaluate(ctx),
        memory::ID => memory::evaluate(ctx),
        host_load::ID => host_load::evaluate(ctx),
        host_fleet_share::ID => host_fleet_share::evaluate(ctx),
        wsl_interop::ID => wsl_interop::evaluate(ctx),
        ci_variables::ID => ci_variables::evaluate(ctx),
        alpha::ID => alpha::evaluate(ctx),
        retirement::ID => retirement::evaluate(ctx),
        backup::ID => backup::evaluate(ctx),
        run_priority::ID => run_priority::evaluate(ctx),
        item_review::ID => item_review::evaluate(ctx),
        waiting::ID => waiting::evaluate(ctx),
        always_failing::ID => always_failing::evaluate(ctx),
        merged_open::ID => merged_open::evaluate(ctx),
        sessions_waiting::ID => sessions_waiting::evaluate(ctx),
        feeder_shadow::ID => feeder_pick_store::evaluate(ctx),
        feeder_notice::ID => feeder_notice::evaluate(ctx),
        "feeder.error" | "feeder.refusal" | "feeder.stuck" | "feeder.silent" | "hold.unowned" => {
            feeder::evaluate(ctx)
        }
        "timer.failed" | "timer.late" | "timer.noisy" | "units.failed" => units::evaluate(ctx),
        "disk.free" | "disk.growth" => disk::evaluate(ctx),
        disk_refusals::ID => disk_refusals::evaluate(ctx),
        install_current::ID => install_current::evaluate(ctx),
        disk_used::ID => disk_used::evaluate(ctx),
        disk_builds_held::ID => disk_builds_held::evaluate(ctx),
        land_queue::ID => land_queue::evaluate(ctx),
        ci_waiting::ID => ci_waiting::evaluate(ctx),
        "keeper.health" => keeper::evaluate(ctx),
        keeper_routes::ID => keeper_routes::evaluate(ctx),
        fleet_projection::ID => fleet_projection::evaluate(ctx),
        "quota.runway" => quota::evaluate(ctx),
        "session.silent" | "session.expected" | "session.ctx" => sessions::evaluate(ctx),
        "bus.unanswered" | "bus.spool" => bus::evaluate(ctx),
        "ci.main-red" | "integration.unproven" => repo::evaluate(ctx),
        operational::TRAIN_AGE
        | operational::HAND_CUT
        | operational::WRITER_EARLY
        | operational::REVIEW_HOLD
        | operational::CI_PRESSURE
        | operational::CLOSE_AGE => operational::evaluate(ctx),
        "oversight.unit" => units::oversight_health(ctx),
        units::keeper_runner::ID => units::keeper_runner::evaluate(ctx),
        units::service_failed::ID => units::service_failed::evaluate(ctx),
        "oversight.stale" => Ok(stale(ctx.heartbeat_age)),
        id => Err(format!("{id} has no evaluator")),
    }
}

/// The subjects a reading saw to be over, which end also while something else is unreadable.
pub(super) fn known_absences<'a>(id: &str, data: &'a Value) -> Vec<&'a str> {
    match id {
        feeder_shadow::ID => feeder_pick_store::known_absences(data),
        "feeder.error" => feeder_error_absences(data),
        sessions_waiting::ID => sessions_waiting::absences(data),
        telemetry::ID => telemetry::absences(data),
        _ => Vec::new(),
    }
}

fn stale(age: Option<i64>) -> Observation {
    let signal = heartbeat_is_stale(age).then(|| {
        let summary = age.map_or_else(
            || "runner heartbeat is missing".into(),
            |age| format!("runner heartbeat age is {age}s"),
        );
        let mut signal = Signal::new("", Severity::Warn, &summary);
        signal.evidence = json!({"age_seconds": age, "max_age_seconds": HEARTBEAT_MAX_AGE});
        signal
    });
    Observation {
        signals: signal.into_iter().collect(),
        data: Value::Null,
        complete: true,
        blind: None,
    }
}
