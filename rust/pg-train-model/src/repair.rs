use super::*;

/// Repair authority moves from dry proof to hand review, deployed split size, then expiry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RepairState {
    Inactive,
    Hand,
    SplitSize,
    Expired,
}

/// An admitted dry run on the current main and a specific rehearsal head.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rehearsal {
    pub main: u64,
    pub dry_head: u64,
    pub passed: bool,
}

/// Coverage of the repair candidate's test run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RepairChecks {
    Affected,
    Full { pr: u64, head: u64 },
}

/// A handoff read from its independently witnessed serving seat.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HandReview {
    pub pr: u64,
    pub head: u64,
    pub family: Family,
    pub serving: Family,
    pub witnessed: bool,
    pub patch: u64,
    pub dependencies: u64,
    pub criteria: u64,
    pub verdict: Verdict,
}

/// Attested source and target of a content-compatible cherry-pick onto current main.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RepairRebase {
    pub source: (u64, u64),
    pub target: (u64, u64),
    pub main: u64,
}

/// A single-key repair and the proof for its exact PR/head and reviewed card.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepairRequest {
    pub pin: Pin,
    pub main: u64,
    pub pr: u64,
    pub head: u64,
    pub result: u64,
    pub dry_head: u64,
    pub keys: BTreeSet<Key>,
    pub card_digest: u64,
    pub paths: BTreeSet<String>,
    pub patch: u64,
    pub dependencies: u64,
    pub criteria: u64,
    pub hunks: Vec<u64>,
    pub checks: RepairChecks,
    pub rebased_from: Option<RepairRebase>,
    pub reviews: Vec<HandReview>,
}

/// The two exact parents, including the named pin and its expected old tip.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CatchUp {
    pub pin: Pin,
    pub repaired_main: u64,
}

/// Verified integration or a conflict that leaves both parents in place.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Reconciliation {
    Conflict,
    Merged { tip: u64, retained: BTreeSet<u64> },
}

/// Compare-and-swap input of the alpha publisher.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Publication {
    pub pin: Pin,
    pub expected: u64,
}

/// Observation from a protected push on that exact input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PushOutcome {
    Published,
    TrailerRefusal,
}

#[derive(Clone, Debug)]
pub(crate) struct Repair {
    pub state: RepairState,
    pub pin: Pin,
    pub published: u64,
    rehearsal: Option<Rehearsal>,
    debt: Option<u64>,
    conflict: Option<CatchUp>,
    merges: BTreeMap<u64, RepairRequest>,
    catchups: Vec<(CatchUp, Reconciliation)>,
    publications: Vec<(Publication, PushOutcome)>,
}

impl Repair {
    /// Start the journal at the admitted pin and published alpha.
    pub fn new(config: &CampaignConfig) -> Self {
        Self {
            state: RepairState::Inactive,
            pin: Pin {
                name: config.pin,
                tip: config.pin_tip,
            },
            published: config.published,
            rehearsal: None,
            debt: None,
            conflict: None,
            merges: BTreeMap::new(),
            catchups: Vec::new(),
            publications: Vec::new(),
        }
    }

    /// Require exact pin and no pending repair reconciliation for promotion.
    pub fn require_published(&self, pin: Pin) -> Result<(), Refusal> {
        if self.pin != pin || self.published != pin.tip || self.debt.is_some() {
            return Err(Refusal::Pin);
        }
        Ok(())
    }
}

impl Model {
    /// Return the repair mode for a campaign.
    pub fn repair_state(&self) -> Option<RepairState> {
        self.campaign.as_ref().map(|c| c.repair.state)
    }

    /// Return the current named staging pin.
    pub fn pin(&self) -> Result<Pin, Refusal> {
        Ok(self.campaign()?.repair.pin)
    }

    /// Whether the current reconciled tip still needs publication.
    pub fn publication_pending(&self) -> Result<bool, Refusal> {
        let repair = &self.campaign()?.repair;
        Ok(repair.pin.tip != repair.published)
    }

    /// Return recorded protected publication outcomes in arrival order.
    pub fn publication_history(&self) -> Result<&[(Publication, PushOutcome)], Refusal> {
        Ok(&self.campaign()?.repair.publications)
    }

    /// Expose both unresolved conflict parents.
    pub fn conflict(&self) -> Result<Option<CatchUp>, Refusal> {
        Ok(self.campaign()?.repair.conflict)
    }

    /// Validate a dry rehearsal without enabling repair or moving refs.
    pub fn rehearse_repair(&self, proof: Rehearsal) -> Result<(), Refusal> {
        self.campaign()?;
        if proof.main != self.tip || !proof.passed || proof.dry_head == proof.main {
            return Err(Refusal::RepairProof);
        }
        Ok(())
    }

    /// Activate the campaign using a passing rehearsal against current main.
    pub fn activate_repair(&mut self, proof: Rehearsal) -> Result<(), Refusal> {
        self.rehearse_repair(proof)?;
        let repair = &mut self.campaign_mut()?.repair;
        if repair.state == RepairState::Hand && repair.rehearsal == Some(proof) {
            return Ok(());
        }
        if repair.state != RepairState::Inactive {
            return Err(Refusal::RepairInactive);
        }
        repair.rehearsal = Some(proof);
        repair.state = RepairState::Hand;
        Ok(())
    }

    /// Switch the active campaign off the hand path on deployed split-size PASS.
    pub fn deploy_split_size(&mut self, passed: bool) -> Result<(), Refusal> {
        let repair = &mut self.campaign_mut()?.repair;
        if !passed {
            return Err(Refusal::RepairProof);
        }
        if !matches!(repair.state, RepairState::Hand | RepairState::SplitSize) {
            return Err(Refusal::RepairInactive);
        }
        repair.state = RepairState::SplitSize;
        Ok(())
    }

    /// Merge an exact single-key hand-reviewed repair and open catch-up debt atomically.
    pub fn merge_repair(&mut self, req: RepairRequest) -> Result<(), Refusal> {
        let c = self.campaign()?;
        if let Some(saved) = c.repair.merges.get(&req.result) {
            return if saved == &req {
                Ok(())
            } else {
                Err(Refusal::ReplayConflict)
            };
        }
        if c.repair.state != RepairState::Hand {
            return Err(Refusal::RepairInactive);
        }
        if c.repair.debt.is_some() {
            return Err(Refusal::CatchUpPending);
        }
        if req.pin != c.repair.pin {
            return Err(Refusal::Pin);
        }
        if req.main != self.tip
            || req.main == req.result
            || req.main == req.head
            || req.checks
                != (RepairChecks::Full {
                    pr: req.pr,
                    head: req.head,
                })
            || c.repair
                .rehearsal
                .is_none_or(|dry| dry.dry_head != req.dry_head)
        {
            return Err(Refusal::RepairProof);
        }
        if req.keys != [c.config.key].into()
            || req.card_digest != c.config.card_digest
            || req.paths.is_empty()
            || !req.paths.is_subset(&c.config.write_set)
        {
            return Err(Refusal::RepairScope);
        }
        let exact = (req.pr, req.head);
        let rebase = req
            .rebased_from
            .filter(|proof| proof.target == exact && proof.main == req.main);
        if req.rebased_from != rebase {
            return Err(Refusal::RepairProof);
        }
        let mut families = BTreeSet::new();
        if req.hunks.is_empty()
            || req.reviews.iter().any(|review| {
                let origin = (review.pr, review.head);
                (origin != exact && rebase.is_none_or(|proof| proof.source != origin))
                    || review.patch != req.patch
                    || review.dependencies != req.dependencies
                    || review.criteria != req.criteria
                    || review.verdict != Verdict::Pass
                    || !c
                        .config
                        .reviewers
                        .admits(review.family, review.serving, review.witnessed)
                    || !families.insert(review.family)
            })
            || families.len() < 2
        {
            return Err(Refusal::RepairReview);
        }
        self.advance_main(req.main, req.result)?;
        let repair = &mut self.campaign_mut()?.repair;
        repair.debt = Some(req.result);
        repair.merges.insert(req.result, req);
        Ok(())
    }

    /// Update the staging pin after normal alpha intake.
    pub fn move_pin(&mut self, expected: Pin, tip: u64) -> Result<(), Refusal> {
        let repair = &mut self.campaign_mut()?.repair;
        if repair.pin != expected {
            return Err(Refusal::Pin);
        }
        if repair.debt.is_some() {
            return Err(Refusal::CatchUpPending);
        }
        repair.pin.tip = tip;
        if tip != expected.tip {
            self.invalidate_manifest();
        }
        Ok(())
    }

    /// Record a conflict or clear debt by moving the exact pin with both histories retained.
    pub fn catch_up(&mut self, event: CatchUp, outcome: Reconciliation) -> Result<(), Refusal> {
        let main = self.tip;
        let repair = &mut self.campaign_mut()?.repair;
        if repair.catchups.contains(&(event, outcome.clone())) {
            return Ok(());
        }
        if event.pin != repair.pin {
            return Err(Refusal::Pin);
        }
        if repair.debt != Some(event.repaired_main) || main != event.repaired_main {
            return Err(Refusal::CatchUpProof);
        }
        match &outcome {
            Reconciliation::Conflict => repair.conflict = Some(event),
            Reconciliation::Merged { tip, retained } => {
                if *tip == event.pin.tip
                    || !retained.contains(&event.pin.tip)
                    || !retained.contains(&main)
                {
                    return Err(Refusal::CatchUpProof);
                }
                repair.pin.tip = *tip;
                repair.conflict = None;
                repair.debt = None;
            }
        }
        let moved = repair.pin != event.pin;
        repair.catchups.push((event, outcome));
        if moved {
            self.invalidate_manifest();
        }
        Ok(())
    }

    /// Observe the protected publication attempt without discarding an unpublished tip.
    pub fn publish_pin(&mut self, event: Publication, outcome: PushOutcome) -> Result<(), Refusal> {
        let repair = &mut self.campaign_mut()?.repair;
        if event.pin != repair.pin {
            return Err(Refusal::Pin);
        }
        if repair.publications.contains(&(event, outcome)) {
            return Ok(());
        }
        if repair.published != event.expected {
            return Err(Refusal::Pin);
        }
        if outcome == PushOutcome::Published {
            repair.published = event.pin.tip;
        }
        repair.publications.push((event, outcome));
        Ok(())
    }
}
