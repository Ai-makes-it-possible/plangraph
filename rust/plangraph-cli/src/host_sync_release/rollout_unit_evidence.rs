//! Persist unresolved reruns and bind carried failures to one shared pending generation.
use super::{
    markers, state_path,
    unit_retry::{self, Boundary, ResultOfRerun},
    Cycle,
};
use crate::{
    atomic,
    oversight::{self, ReprobeObservation},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path};

#[derive(Default, Deserialize, Serialize)]
struct Evidence {
    pending: Option<Pending>,
    probes: Vec<Probe>,
}

#[derive(Deserialize, Serialize)]
struct Pending {
    candidate: String,
    prior: String,
    generation: String,
    failures: BTreeMap<String, String>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Probe {
    candidate: String,
    boundary: Boundary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delivery: Option<Delivery>,
}

#[derive(Clone, Deserialize, Serialize)]
enum Delivery {
    Recovered,
    Failed,
    Superseded,
}

#[derive(Default)]
pub(super) struct UnitHealth {
    pub(super) failures: BTreeMap<String, String>,
    pub(super) recovered: Vec<String>,
}

impl Evidence {
    /// Read the host-local journal with the rollout lock already held.
    fn load(home: &Path) -> Result<Self, String> {
        let path = state_path(home).join("rollout-unit-evidence.json");
        atomic::regular(&path).map_err(|_| "unit evidence is not a regular file")?;
        match fs::read(path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|_| "invalid rollout unit evidence".into())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(_) => Err("cannot read rollout unit evidence".into()),
        }
    }

    /// Publish a complete private journal before a release receipt or rollback.
    fn save(&self, home: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|_| "cannot encode rollout unit evidence")?;
        atomic::write(&state_path(home).join("rollout-unit-evidence.json"), &bytes)
            .map_err(|_| "cannot write rollout unit evidence".into())
    }
}

impl Cycle<'_> {
    /// Carry only failed invocations belonging to the exact live shared marker and prior release.
    pub(super) fn carryover(
        &self,
        shared: &Path,
        active: &str,
        prior_good: Option<&str>,
    ) -> BTreeMap<String, String> {
        let result = (|| {
            let Some(prior) = prior_good.filter(|prior| *prior == active) else {
                return Ok(None);
            };
            let Some(generation) = markers::pending_generation(shared, &self.sha)? else {
                return Ok(None);
            };
            let pending = Evidence::load(self.home)?.pending.filter(|pending| {
                pending.candidate == self.sha
                    && pending.prior == prior
                    && pending.generation == generation
            });
            Ok::<_, String>(pending)
        })();
        match result {
            Ok(pending) => pending.map_or_else(BTreeMap::new, |pending| pending.failures),
            Err(error) => {
                eprintln!("WARN host-sync unit evidence: {error}");
                BTreeMap::new()
            }
        }
    }

    /// Record the exact first-cycle failure identities before restoring the previous release.
    pub(super) fn remember_unit_failure(
        &self,
        prior: &str,
        generation: String,
    ) -> Result<(), String> {
        let mut evidence = Evidence::load(self.home)?;
        evidence.pending = Some(Pending {
            candidate: self.sha.clone(),
            prior: prior.to_owned(),
            generation,
            failures: self.unit_health.failures.clone(),
        });
        evidence.save(self.home)
    }

    /// Return definitive rerun failures while preserving separate recovery and follow-up evidence.
    pub(super) fn observe_reruns(&mut self, units: &[String]) {
        let mut unresolved = Vec::new();
        for (boundary, result) in unit_retry::rerun(&self.config.repo, units) {
            match result {
                ResultOfRerun::Recovered => {
                    eprintln!(
                        "WARN host-sync unit recovered: {}",
                        pg_worker_core::redact::redact(&boundary.unit)
                    );
                    self.unit_health.recovered.push(boundary.unit);
                }
                ResultOfRerun::Failed(invocation) => {
                    self.unit_health.failures.insert(boundary.unit, invocation);
                }
                ResultOfRerun::Unknown(cause) => {
                    eprintln!(
                        "NOT VERIFIED {}: {cause}",
                        pg_worker_core::redact::redact(&boundary.unit)
                    );
                    unresolved.push((boundary, cause));
                }
            }
        }
        if unresolved.is_empty() {
            return;
        }
        let observations: Vec<_> = unresolved
            .iter()
            .map(|(boundary, cause)| {
                ReprobeObservation::unverified(&self.sha, &boundary.unit, cause)
            })
            .collect();
        let save = Evidence::load(self.home).and_then(|mut evidence| {
            for (boundary, _) in &unresolved {
                evidence.probes.retain(|probe| {
                    probe.candidate != self.sha || probe.boundary.unit != boundary.unit
                });
                evidence.probes.push(Probe {
                    candidate: self.sha.clone(),
                    boundary: boundary.clone(),
                    delivery: None,
                });
            }
            evidence.save(self.home)
        });
        if let Err(error) = save {
            eprintln!("WARN host-sync unit evidence: {error}");
        }
        if let Err(error) = oversight::release_reprobe(self.home, &self.config.host, &observations)
        {
            eprintln!("FAIL host-sync inbox: {error}");
        }
    }

    /// Reconcile outstanding observations without starting any unit or revisiting rollback.
    pub(super) fn reprobe_units(&self, active: &str, shared: &Path) -> Result<(), String> {
        let mut evidence = Evidence::load(self.home)?;
        if evidence.probes.is_empty() {
            return Ok(());
        }
        let verified = super::receipt(shared, active, &self.config.host)?
            && super::readback(
                &self.config.repo,
                active,
                self.home,
                self.config.with_keeper_backup,
                super::super::Readback::Artifacts,
            )
            .is_ok();
        let boundaries = evidence
            .probes
            .iter()
            .filter(|probe| verified && probe.candidate == active && probe.delivery.is_none())
            .map(|probe| probe.boundary.clone())
            .collect();
        let results: BTreeMap<_, _> = unit_retry::reprobe(&self.config.repo, boundaries)
            .into_iter()
            .map(|(boundary, result)| (boundary.unit, result))
            .collect();
        let mut observations = Vec::new();
        for probe in &mut evidence.probes {
            let unit = &probe.boundary.unit;
            let candidate = &probe.candidate;
            if probe.delivery.is_none() {
                probe.delivery = if candidate != active {
                    Some(Delivery::Superseded)
                } else {
                    match results.get(unit) {
                        Some(ResultOfRerun::Recovered) => Some(Delivery::Recovered),
                        Some(ResultOfRerun::Failed(_)) => Some(Delivery::Failed),
                        _ => None,
                    }
                };
            }
            let observation = match probe.delivery {
                Some(Delivery::Recovered) => ReprobeObservation::recovered(candidate, unit),
                Some(Delivery::Failed) => ReprobeObservation::failed(candidate, unit),
                Some(Delivery::Superseded) => {
                    ReprobeObservation::unverified(candidate, unit, "candidate is no longer active")
                }
                None => {
                    let cause = match results.get(unit) {
                        Some(ResultOfRerun::Unknown(cause)) => *cause,
                        _ => "candidate activation could not be verified",
                    };
                    ReprobeObservation::unverified(candidate, unit, cause)
                }
            };
            observations.push(observation);
        }
        // A contended inbox must preserve the proven result even if the release changes.
        evidence.save(self.home)?;
        oversight::release_reprobe(self.home, &self.config.host, &observations)
            .map_err(|error| format!("inbox: {error}"))?;
        evidence.probes.retain(|probe| probe.delivery.is_none());
        evidence.save(self.home)
    }
}
