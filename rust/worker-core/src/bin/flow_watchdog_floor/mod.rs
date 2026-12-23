//! The floor of legs: alert when fewer of the watched model legs are usable than the floor.

use super::Alert;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

const DEFAULT_FLOOR: usize = 2;
/// How long a limit that names no reset time counts.
const UNDATED_LIMIT_S: f64 = 3600.0;
const ACTIVE: &str = "leg-floor";

/// The leg part of a snapshot: the watched legs and the newest observation of each scope.
#[derive(Default, Deserialize)]
pub(super) struct Legs {
    #[serde(default)]
    leg_state: Option<Vec<Observation>>,
    /// The watched legs. Without the list the floor cannot be judged.
    #[serde(default)]
    leg_keys: Vec<String>,
    #[serde(default)]
    leg_floor: Option<usize>,
}

#[derive(Deserialize)]
struct Observation {
    leg: String,
    observed_at: f64,
    status: u16,
    reset_at: Option<f64>,
    source: String,
}

impl Observation {
    /// Whether this scope is limited or failing at `at`.
    fn down(&self, at: f64) -> bool {
        self.status >= 400
            && self.source != "probe_failed_leg_serving"
            && !self.source.starts_with("recovered-")
            && self
                .reset_at
                .map_or(at - self.observed_at <= UNDATED_LIMIT_S, |reset| reset > at)
    }
}

impl Legs {
    /// Whether this snapshot leaves the standing alert `line` undecided.
    pub(super) fn retains(&self, line: &str) -> bool {
        line == ACTIVE && (self.leg_state.is_none() || self.leg_keys.is_empty())
    }

    /// One alert while the usable legs are below the floor. A leg is down when every scope
    /// observed for it is down; a leg never observed counts as usable. A snapshot that does not
    /// name the watched legs (an older collector) is not judged: the legs it happens to list
    /// are not all there are.
    pub(super) fn alert(&self, at: u64) -> Option<Alert> {
        let rows = self.leg_state.as_ref()?;
        if self.leg_keys.is_empty() {
            return None;
        }
        let mut scopes = BTreeMap::<&str, Vec<&Observation>>::new();
        for row in rows {
            scopes.entry(&row.leg).or_default().push(row);
        }
        let watched: BTreeSet<&str> = self.leg_keys.iter().map(String::as_str).collect();
        let mut down = Vec::new();
        for leg in &watched {
            let Some(rows) = scopes.get(leg) else {
                continue;
            };
            if rows.iter().all(|row| row.down(at as f64)) {
                let since = rows.iter().map(|row| row.observed_at as u64).max();
                down.push((*leg, since.unwrap_or(at)));
            }
        }
        // A floor above the number of watched legs could never be met.
        let floor = self.leg_floor.unwrap_or(DEFAULT_FLOOR).min(watched.len());
        let usable = watched.len() - down.len();
        if usable >= floor {
            return None;
        }
        let names: Vec<String> = down
            .iter()
            .map(|(leg, _)| serde_json::to_string(leg).expect("strings serialize as JSON"))
            .collect();
        // The floor was breached when the leg that went below it was lost.
        let mut times: Vec<u64> = down.iter().map(|(_, since)| *since).collect();
        times.sort_unstable();
        Some(Alert {
            message: format!(
                "{ACTIVE} usable={usable} floor={floor} down={}",
                names.join(",")
            ),
            active: ACTIVE.to_owned(),
            recipient: None,
            since: times.get(watched.len() - floor).copied(),
        })
    }
}
