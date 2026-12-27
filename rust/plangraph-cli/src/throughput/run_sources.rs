//! Diagnose the configured writer and quota inputs on each collector tick.
use super::runs::{roots, seconds, Inputs};
use super::{
    read_input,
    sources::{Source, State},
};
use super::{run_sessions, Env};
use crate::feeder::quota::{observed, stamp_ns};
use serde_json::Value;
use std::path::Path;

impl Inputs {
    /// Load what a tick can read. A record or source it cannot read is left out and named,
    /// with the age of the newest record as of `now`.
    pub(in crate::throughput) fn load_for_tick(
        env: &Env,
        repo: &str,
        now: i64,
        quota_failed: bool,
    ) -> (Self, [Source; 3]) {
        const RECORDS: &str = "writer_records";
        const QUOTA: &str = "quota";
        let configured = |name| env.get(name).filter(|value: &&String| !value.is_empty());
        let mut broken = false;
        let mut inputs = Self::load_records(
            env,
            |_| true,
            true,
            |_| {
                broken = true;
                Ok(())
            },
        )
        .unwrap_or_default();
        let newest = inputs
            .writers()
            .filter_map(|run| seconds(&run["ended"]).or_else(|| seconds(&run["started"])))
            .max();
        let mut records = if roots(env).next().is_none() {
            Source::new(RECORDS, State::NotSet)
        } else if inputs.writers().next().is_none() {
            Source::new(RECORDS, State::Empty)
        } else {
            Source::aged(RECORDS, newest, now, 86_400)
        };
        if broken {
            records.state = State::Unreadable;
            records.last = newest;
        }
        let quota = match configured("PLANGRAPH_THROUGHPUT_QUOTA") {
            None => Source::new(QUOTA, State::NotSet),
            Some(_) if quota_failed => Source::new(QUOTA, State::Unreadable),
            Some(path) => match read_input(Path::new(path)) {
                Ok(Value::Array(rows)) if rows.is_empty() => Source::new(QUOTA, State::Empty),
                Ok(Value::Array(rows)) => {
                    let newest = rows
                        .iter()
                        .filter_map(|row| stamp_ns(observed(row)?))
                        .filter_map(|ns| i64::try_from(ns.div_euclid(1_000_000_000)).ok())
                        .max();
                    inputs.quota = Some(Value::Array(rows));
                    Source::aged(QUOTA, newest, now, 10_800)
                }
                _ => Source::new(QUOTA, State::Unreadable),
            },
        };
        inputs.native_sessions = inputs.session_ids();
        let name = run_sessions::SOURCE;
        let harness = match run_sessions::home(env) {
            Some(home) => match run_sessions::read(
                home,
                &inputs.native_sessions,
                &run_sessions::repositories(env, repo),
            ) {
                Ok(sessions) => {
                    let latest = sessions
                        .rows
                        .iter()
                        .map(|(_, row)| row)
                        .chain(sessions.joined.values())
                        .filter_map(|row| row.last)
                        .max();
                    inputs.joined_usage = sessions.joined;
                    inputs.harness_rows = sessions.rows;
                    inputs.harness_coverage = Some((sessions.unknown, sessions.skipped));
                    if sessions.incomplete {
                        let mut source = Source::new(name, State::Unreadable);
                        source.last = latest;
                        source
                    } else if latest.is_none() && sessions.unknown == 0 {
                        Source::new(name, State::Empty)
                    } else {
                        Source::aged(name, latest, now, 86_400)
                    }
                }
                Err(_) => Source::new(name, State::Unreadable),
            },
            None => Source::new(name, State::NotSet),
        };
        (inputs, [records, quota, harness])
    }
}
