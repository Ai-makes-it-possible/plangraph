//! Values a service actually loaded, with the reporting timer's own freshness bound.
use super::running::{stamp, Report};
use chrono::{DateTime, Utc};
use pg_worker_core::{
    private_words::PrivateWords,
    settings_report::{public_loads, PublicLoad},
};
use serde_json::Value;

/// The receipts already carried by the agent inventory and feeder tick.
pub(super) struct Loaded(Vec<PublicLoad>);

impl Loaded {
    /// Decode only receipts that still pass the publisher's public settings rules.
    pub(super) fn new(
        agents: Option<&Value>,
        feeder: Option<&Value>,
        words: &PrivateWords,
    ) -> Self {
        let inventories = agents
            .and_then(|data| data["hosts"].as_array())
            .into_iter()
            .flatten();
        Self(
            inventories
                .chain(feeder)
                .flat_map(|row| public_loads(&row["settings_loads"], words))
                .collect(),
        )
    }

    /// Use the affected host's fresh answer for its registry keys, or the publisher's for shared
    /// keys. Use the newest fresh answer from any host when the preferred host is silent.
    /// Old answers give their age but carry no running value.
    pub(super) fn answer(
        &self,
        file: &str,
        key: &[String],
        here: &str,
        local_profile: bool,
        now: DateTime<Utc>,
    ) -> Option<(Report, Option<&str>)> {
        let preferred = match key {
            [table, host, ..] if file == "hosts.json" && table == "hosts" => host,
            _ => here,
        };
        let age = |load: &PublicLoad| now.timestamp().saturating_sub(load.at);
        let (load, at) = self
            .0
            .iter()
            .filter(|load| load.file == file && age(load) >= 0)
            .filter(|load| !local_profile || load.host == here)
            .filter_map(|load| Some((load, DateTime::from_timestamp(load.at, 0)?)))
            // The newest file load supersedes its earlier values, including keys it omitted.
            .max_by_key(|(load, _)| {
                let fresh = age(load) <= load.interval_seconds;
                (fresh, fresh && load.host == preferred, load.at)
            })?;
        let at = stamp(at);
        if age(load) > load.interval_seconds {
            let reason = format!("the service last reported {} seconds ago", age(load));
            return Some((Err((reason, Some(at))), None));
        }
        let value = load.values.iter().find(|reading| reading.key == key);
        match value {
            Some(reading) => Some((Ok((reading.value.clone(), at)), Some(&load.host))),
            None => Some((
                Err(("the service did not report this key".into(), Some(at))),
                None,
            )),
        }
    }
}
