//! Executable specification of train selection, evidence publication and consumption.
//! Each call represents one atomic actor step. All identities are local to one model repository.
mod audit;
mod coverage;
pub mod dynamics;
mod go;
mod repair;
mod retry;
mod selection;
mod types;

use std::collections::{BTreeMap, BTreeSet};

use audit::Audit;
pub use coverage::*;
use go::Slots;
pub use repair::*;
pub use retry::*;
pub use selection::*;
pub use types::*;

/// State of one repository's abstract train actors.
#[derive(Clone, Debug)]
pub struct Model {
    tip: u64,
    main: MainRun,
    queue: Vec<Part>,
    landed: BTreeSet<PartHead>,
    seats: BTreeMap<u64, Subject>,
    reviewed_parts: BTreeSet<PartHead>,
    active: Option<Frozen>,
    last_train: Option<u64>,
    campaign: Option<Campaign>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Part {
    head: PartHead,
    parent: Option<PartHead>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Subject {
    Part(PartHead),
    Delta(Binding),
}

#[derive(Clone, Debug)]
struct Frozen {
    id: u64,
    base: u64,
    parts: Vec<Part>,
    pushed: Option<Pushed>,
    candidate: Option<Binding>,
}

#[derive(Clone, Debug)]
struct Pushed {
    binding: Binding,
    observed_head: u64,
    latest_attempt: Option<Attempt>,
    go: Option<GoRow>,
    suite: Option<SuiteReceipt>,
}

impl Model {
    /// Start with one observation of main and an empty train queue.
    pub fn new(main: MainRun) -> Self {
        Self {
            tip: main.tip,
            main,
            queue: Vec::new(),
            landed: BTreeSet::new(),
            seats: BTreeMap::new(),
            reviewed_parts: BTreeSet::new(),
            active: None,
            last_train: None,
            campaign: None,
        }
    }

    /// Record an authoritative movement of main, separate from its full-run verdict.
    pub fn advance_main(&mut self, expected: u64, tip: u64) -> Result<(), Refusal> {
        if self.tip != expected {
            return Err(Refusal::StaleBase);
        }
        if self.tip != tip {
            self.tip = tip;
            // Returning to the same tip later must still require a new observation.
            self.main.green = false;
        }
        Ok(())
    }

    /// Accept a newer full-run observation only for the current main tip.
    pub fn observe_main(&mut self, run: MainRun) {
        if run.tip == self.tip && run.order > self.main.order {
            self.main = run;
        }
    }

    fn require_main(&self, base: u64) -> Result<(), Refusal> {
        if self.tip != base {
            return Err(Refusal::StaleBase);
        }
        if self.main.tip != base || !self.main.green {
            return Err(Refusal::MainNotGreen);
        }
        Ok(())
    }

    fn claim_seat(&mut self, seat: u64, subject: Subject) -> Result<(), Refusal> {
        if self.seats.get(&seat).is_some_and(|owner| *owner != subject) {
            return Err(Refusal::SeatOwned);
        }
        self.seats.insert(seat, subject);
        Ok(())
    }

    fn frozen(&self, train: u64) -> Result<&Frozen, Refusal> {
        let frozen = self.active.as_ref().ok_or(Refusal::TrainMissing)?;
        if frozen.id != train {
            return Err(Refusal::TrainMismatch);
        }
        Ok(frozen)
    }

    fn frozen_mut(&mut self, train: u64) -> Result<&mut Frozen, Refusal> {
        self.active
            .as_mut()
            .ok_or(Refusal::TrainMissing)
            .and_then(|frozen| {
                if frozen.id == train {
                    Ok(frozen)
                } else {
                    Err(Refusal::TrainMismatch)
                }
            })
    }
}

/// Committed campaign facts retained independently of a frozen build.
#[derive(Clone, Debug)]
struct Campaign {
    config: CampaignConfig,
    repair: Repair,
    inventory: Inventory,
    coverage: Coverage,
    audit: Audit,
    gates: BTreeMap<Binding, GateProof>,
    attempts: BTreeMap<u64, (Binding, BTreeSet<u32>)>,
    suites: BTreeMap<(Binding, Attempt), SuiteReceipt>,
    landed: BTreeMap<Binding, BTreeMap<SeatId, u8>>,
    deployed: BTreeSet<Milestone>,
}

impl Model {
    /// Start the same train actors in campaign mode with pinned protected settings.
    pub fn new_campaign(main: MainRun, config: CampaignConfig) -> Self {
        let mut model = Self::new(main);
        model.campaign = Some(Campaign {
            repair: Repair::new(&config),
            config,
            inventory: Inventory::default(),
            coverage: Coverage::default(),
            audit: Audit::default(),
            gates: BTreeMap::new(),
            attempts: BTreeMap::new(),
            suites: BTreeMap::new(),
            landed: BTreeMap::new(),
            deployed: BTreeSet::new(),
        });
        model
    }

    /// Access campaign facts for campaign-only transitions.
    fn campaign(&self) -> Result<&Campaign, Refusal> {
        self.campaign.as_ref().ok_or(Refusal::CampaignOnly)
    }

    /// Mutate the journal only after admission checks have succeeded.
    fn campaign_mut(&mut self) -> Result<&mut Campaign, Refusal> {
        self.campaign.as_mut().ok_or(Refusal::CampaignOnly)
    }
}

/// Deployment milestones for live import and for quota reseating (G2b and U3).
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Milestone {
    R2,
    L1,
    G1,
    G2b,
    G3,
    G4,
    T2,
    U3,
}

/// The deployment barrier for L4.
pub const IMPORT_MILESTONES: [Milestone; 7] = [
    Milestone::R2,
    Milestone::L1,
    Milestone::G1,
    Milestone::G2b,
    Milestone::G3,
    Milestone::G4,
    Milestone::T2,
];

/// A ledger key, claimed destination of the original review, and original receipt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportRow {
    pub id: u64,
    pub expected: Binding,
    pub vote: Vote,
}

/// The reason a scanned row cannot count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportGap {
    Witness,
    Stale,
    Scope,
    Missing,
    Duplicate,
}

/// Stable import result even on replay.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportOutcome {
    Credited,
    Negative,
    Held(ImportGap),
}

impl Model {
    /// Record a deployed actor used in the import and quota prerequisites.
    pub fn deploy(&mut self, milestone: Milestone) -> Result<(), Refusal> {
        self.campaign_mut()?.deployed.insert(milestone);
        Ok(())
    }

    /// Return scanned ledger identities without changing authoritative state.
    pub fn scan_import(&self, rows: &[ImportRow]) -> Vec<u64> {
        rows.iter()
            .map(|r| r.id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// Count committed import decisions including rows held for missing evidence.
    pub fn import_count(&self) -> Result<usize, Refusal> {
        Ok(self.campaign()?.coverage.imports.len())
    }

    /// Import an exact review observation once after every deployment and manifest check.
    pub fn import_vote(
        &mut self,
        binding: Binding,
        row: ImportRow,
    ) -> Result<ImportOutcome, Refusal> {
        let c = self.campaign()?;
        if let Some((target, saved, outcome)) = c.coverage.imports.get(&row.id) {
            return if *target == binding && saved == &row {
                Ok(*outcome)
            } else {
                Err(Refusal::ReplayConflict)
            };
        }
        if !IMPORT_MILESTONES.iter().all(|m| c.deployed.contains(m)) {
            return Err(Refusal::ImportUnavailable);
        }
        self.require_candidate(binding)?;
        let verdict = row.vote.verdict;
        let outcome = match c.import_gap(binding, &row) {
            Some(gap) => ImportOutcome::Held(gap),
            None => match self.record_vote(row.vote.clone()) {
                Ok(()) if verdict == Verdict::Pass => ImportOutcome::Credited,
                Ok(()) => ImportOutcome::Negative,
                Err(Refusal::Slot | Refusal::ReplayConflict) => {
                    ImportOutcome::Held(ImportGap::Duplicate)
                }
                Err(error) => return Err(error),
            },
        };
        self.campaign_mut()?
            .coverage
            .imports
            .insert(row.id, (binding, row, outcome));
        Ok(outcome)
    }
}

impl Campaign {
    /// Check both sides of an import before attaching the original receipt.
    fn import_gap(&self, binding: Binding, row: &ImportRow) -> Option<ImportGap> {
        let vote = &row.vote;
        if row.expected != vote.origin || !self.coverage.manifests.contains_key(&vote.origin) {
            return Some(ImportGap::Stale);
        }
        let (Ok(old), Ok(new)) = (
            self.scope(vote.origin, vote.scope),
            self.scope(binding, vote.scope),
        ) else {
            return Some(ImportGap::Scope);
        };
        if !vote.evidence.complete() || !old.evidence.complete() || !new.evidence.complete() {
            return Some(ImportGap::Missing);
        }
        if binding != vote.origin && !new.compatible(old) {
            return Some(ImportGap::Scope);
        }
        if old.evidence != vote.evidence
            || !self
                .config
                .reviewers
                .admits(vote.family, vote.serving, vote.witnessed)
        {
            return Some(ImportGap::Witness);
        }
        if self
            .coverage
            .votes
            .get(&vote.scope)
            .is_some_and(|votes| votes.contains(vote))
        {
            return Some(ImportGap::Duplicate);
        }
        None
    }
}

impl Model {
    /// Keep committed campaign facts and discard an unsealed builder binding.
    pub fn restart(&mut self) -> Result<(), Refusal> {
        self.campaign()?;
        if self
            .active
            .as_ref()
            .is_some_and(|frozen| frozen.pushed.is_none())
        {
            self.active = None;
        }
        Ok(())
    }

    /// Return the current versions linked to a candidate, without changing its landing record.
    pub fn audit_links(&self, binding: Binding) -> Result<BTreeMap<SeatId, u8>, Refusal> {
        Ok(self
            .campaign()?
            .audit
            .links
            .get(&binding)
            .cloned()
            .unwrap_or_default())
    }

    /// Return the assignment links recorded atomically with the landing.
    pub fn landed_audits(&self, binding: Binding) -> Result<&BTreeMap<SeatId, u8>, Refusal> {
        self.campaign()?
            .landed
            .get(&binding)
            .ok_or(Refusal::TrainMissing)
    }
}
