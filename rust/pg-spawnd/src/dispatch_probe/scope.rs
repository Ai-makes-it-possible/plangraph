//! Select live probe rows before the runner acquires quota or starts a child.

use pg_worker_core::routing_policy::{project_candidates, LegTransportFacts};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    io::{Read, Write},
};

#[derive(Deserialize)]
struct Leg {
    id: String,
    harness: String,
    model: String,
    #[serde(default)]
    roles: Vec<String>,
    disabled: Option<String>,
    expires: Option<f64>,
}

#[derive(Deserialize)]
struct Scope {
    registered: Vec<(Leg, bool)>,
    reviewers: Vec<Leg>,
    ids: BTreeSet<String>,
    all_writers: bool,
    #[serde(default)]
    all_reviewers: bool,
    role: Option<String>,
    dual_role: String,
    now: Option<f64>,
}

#[derive(Default, Serialize)]
struct Selection {
    selected: Vec<usize>,
    review_ids: Vec<String>,
    scheduled: bool,
}

impl Leg {
    /// Apply the launch policy to the actual model and harness before a probe starts.
    fn admissible(&self, explicit: bool, now: f64) -> Result<bool, String> {
        let facts =
            LegTransportFacts::new(&self.id, &self.harness, "", None, &self.model, &["probe"])
                .with_disable(self.disabled.as_deref(), self.expires);
        let projection = project_candidates(&[], std::slice::from_ref(&facts), &[], "probe", now);
        match projection.require_binding(&facts) {
            Ok(_) => Ok(true),
            Err(skip) => match skip.code.filter(|_| explicit) {
                Some(code) => Err(format!("{code}: {}", skip.reason)),
                None => Ok(false),
            },
        }
    }
}

impl Scope {
    /// Keep registered writer and pin order, then append the routed reviewers once per ID.
    fn select(self, now: f64) -> Result<Selection, String> {
        let mut selection = Selection {
            scheduled: self.all_reviewers && !self.all_writers && self.ids.is_empty(),
            ..Selection::default()
        };
        let mut seen = BTreeSet::new();
        for (index, (leg, default)) in self.registered.iter().enumerate() {
            let explicit = self.ids.contains(&leg.id);
            let writer = self.all_writers
                && *default
                && leg
                    .roles
                    .iter()
                    .any(|role| matches!(role.as_str(), "implement" | "fix"));
            if (explicit || writer) && leg.admissible(explicit, now)? && seen.insert(&leg.id) {
                selection.selected.push(index);
                if leg.id == self.dual_role && explicit && !self.all_writers && self.role.is_none()
                {
                    selection.review_ids.push(leg.id.clone());
                }
            }
        }
        for (index, leg) in self.reviewers.iter().enumerate() {
            if leg.admissible(false, now)? && seen.insert(&leg.id) {
                selection.selected.push(self.registered.len() + index);
                selection.review_ids.push(leg.id.clone());
            }
        }
        Ok(selection)
    }
}

/// Read resolved scope facts and emit positions in the supplied registered and reviewer rows.
pub(crate) fn select_scope(input: impl Read, out: &mut dyn Write) -> Result<(), String> {
    let scope: Scope = serde_json::from_reader(input).map_err(|error| error.to_string())?;
    let now = scope.now.unwrap_or_else(pg_worker_core::run::finalize::now);
    let result = scope.select(now)?;
    serde_json::to_writer(&mut *out, &result).map_err(|error| error.to_string())?;
    writeln!(out).map_err(|error| error.to_string())
}
