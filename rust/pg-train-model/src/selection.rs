use super::*;

impl Model {
    /// Record the part's current head and its exact dependency, preserving its queue position.
    pub fn register(&mut self, head: PartHead, parent: Option<PartHead>) {
        if self.campaign.is_some() {
            return;
        }
        let part = Part { head, parent };
        if let Some(current) = self.queue.iter_mut().find(|entry| entry.head.id == head.id) {
            *current = part;
        } else {
            self.queue.push(part);
        }
    }

    /// Record a witnessed ACCEPT on the current part head and retain its run ownership.
    pub fn accept_part(&mut self, head: PartHead, seat: u64) -> Result<(), Refusal> {
        if self.campaign.is_some() {
            return Err(Refusal::Intake);
        }
        if !self.queue.iter().any(|part| part.head == head) {
            return Err(Refusal::PartMoved);
        }
        self.claim_seat(seat, Subject::Part(head))?;
        self.reviewed_parts.insert(head);
        Ok(())
    }

    /// Freeze an ordered, dependency-closed prefix of the currently reviewed queue.
    pub fn freeze(&mut self, train: u64, cap: usize) -> Result<Vec<PartHead>, Refusal> {
        if self.active.is_some() {
            return Err(Refusal::TrainActive);
        }
        if self.last_train.is_some_and(|previous| previous >= train) {
            return Err(Refusal::TrainIdUsed);
        }
        self.require_main(self.tip)?;

        let parts = match &self.campaign {
            Some(c) => c.inventory.select(&self.landed, cap),
            None => self.generic_selection(cap),
        };
        if parts.is_empty() {
            return Err(Refusal::NoEligibleParts);
        }

        let selected = parts.iter().map(|part| part.head).collect();
        self.active = Some(Frozen {
            id: train,
            base: self.tip,
            parts,
            pushed: None,
            candidate: None,
        });
        self.last_train = Some(train);
        Ok(selected)
    }

    /// Select the earliest eligible exact reviewed head for each remaining generic slot.
    fn generic_selection(&self, cap: usize) -> Vec<Part> {
        let mut included = self.landed.clone();
        let mut parts = Vec::new();
        while parts.len() < cap {
            let next = self.queue.iter().find(|part| {
                self.reviewed_parts.contains(&part.head)
                    && !included.contains(&part.head)
                    && part.parent.is_none_or(|parent| included.contains(&parent))
            });
            let Some(part) = next else { break };
            included.insert(part.head);
            parts.push(*part);
        }
        parts
    }

    /// Bind the frozen selection to the result of the push actor.
    pub fn push(&mut self, binding: Binding) -> Result<(), Refusal> {
        let frozen = self.frozen(binding.train)?;
        if frozen.pushed.is_some() {
            return Err(Refusal::AlreadyPushed);
        }
        if binding.base != frozen.base {
            return Err(Refusal::StaleBase);
        }
        self.require_main(frozen.base)?;
        self.require_current_parts(frozen)?;
        self.require_campaign_promotion(binding)?;
        self.frozen_mut(binding.train)?.pushed = Some(Pushed {
            binding,
            observed_head: binding.head,
            latest_attempt: None,
            go: None,
            suite: None,
        });
        Ok(())
    }

    /// Apply the unpushed cutoff to the named train and leave its parts queued.
    pub fn expire_unpushed(&mut self, train: u64) -> Result<(), Refusal> {
        if self.frozen(train)?.pushed.is_some() {
            return Err(Refusal::AlreadyPushed);
        }
        self.abandon(train)
    }

    /// Close the named train without consuming its selection.
    pub fn abandon(&mut self, train: u64) -> Result<(), Refusal> {
        self.frozen(train)?;
        self.active = None;
        Ok(())
    }

    pub(super) fn require_current_parts(&self, frozen: &Frozen) -> Result<(), Refusal> {
        let present = |part: &Part| match &self.campaign {
            Some(c) => c.inventory.contains(part),
            None => self.queue.contains(part),
        };
        if !frozen.parts.iter().all(present) {
            return Err(Refusal::PartMoved);
        }
        Ok(())
    }
}

impl Model {
    /// Observe the exit code and current review-gate status for the exact managed SHA.
    pub fn observe_gate(&mut self, proof: GateProof) -> Result<(), Refusal> {
        let manifest = self.require_candidate(proof.binding)?;
        if proof.policy != manifest.candidate.policy {
            return Err(Refusal::Gate);
        }
        self.campaign_mut()?.gates.insert(proof.binding, proof);
        Ok(())
    }

    /// Remove the transient authority of a manifest when its staging pin moves.
    pub(crate) fn invalidate_manifest(&mut self) {
        if let Some(frozen) = &mut self.active {
            frozen.candidate = None;
        }
    }

    /// Resolve the authoritative manifest only while its current protections still bind.
    pub(crate) fn require_candidate(&self, binding: Binding) -> Result<&Manifest, Refusal> {
        let c = self.campaign()?;
        let frozen = self.frozen(binding.train)?;
        if frozen.candidate != Some(binding) || self.tip != binding.base {
            return Err(Refusal::Manifest);
        }
        let manifest = c
            .coverage
            .manifests
            .get(&binding)
            .ok_or(Refusal::Manifest)?;
        if manifest.candidate.pin != c.repair.pin || manifest.candidate.policy != c.config.policy {
            return Err(Refusal::Manifest);
        }
        self.require_current_parts(frozen)?;
        Ok(manifest)
    }

    /// Share the current pin, review gate and audit checks across push, GO and land.
    pub(crate) fn require_campaign_promotion(&self, binding: Binding) -> Result<(), Refusal> {
        let Some(c) = &self.campaign else {
            return Ok(());
        };
        if c.audit.blocked(binding) {
            return Err(Refusal::AuditBlocked);
        }
        let manifest = self.require_candidate(binding)?;
        c.repair.require_published(manifest.candidate.pin)?;
        if !c.gates.get(&binding).is_some_and(|gate| {
            gate.exit == 0
                && gate.status == GateStatus::Success
                && gate.status_head == binding.head
                && gate.policy == c.config.policy
        }) {
            return Err(Refusal::Gate);
        }
        c.require_coverage(binding, manifest)
    }
}

/// Stable identity of an inseparable batch in campaign intake.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct BatchId(pub u64);

/// One exact part and its exact parent binding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PartInput {
    pub head: PartHead,
    pub parent: Option<PartHead>,
}

/// Outside review of one exact head and dependency.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IntakeReceipt {
    pub part: PartInput,
    pub family: Family,
    pub serving: Family,
    pub witnessed: bool,
}

/// Exact review receipts or the early-inventory exception for unchanged heads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IntakeProof {
    Exact(Vec<IntakeReceipt>),
    Historical,
}

/// An ordered, indivisible batch and its current exact-head evidence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Intake {
    pub batch: BatchId,
    pub parts: Vec<PartInput>,
    pub proof: IntakeProof,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Phase {
    Inventory,
    Pending,
    Held(DropEvent),
    Dropped(DropEvent),
    Landed,
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub(crate) intake: Intake,
    pub(crate) phase: Phase,
    pub(crate) rebound: Option<DropEvent>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Inventory {
    pub(crate) entries: Vec<Entry>,
    historical: Option<BTreeSet<BatchId>>,
    pub(crate) recoveries: Vec<(SuiteReceipt, Option<BatchId>, Recovery)>,
    pub(crate) diagnoses: Vec<Diagnosis>,
    pub(crate) retry_prefix: Vec<BatchId>,
    pub(crate) strikes: BTreeMap<BatchId, u32>,
    pub(crate) replacements: BTreeMap<PartHead, PartHead>,
}

impl Inventory {
    /// Take the current entry while leaving every former head reachable in the journal.
    pub(crate) fn current(&self, batch: BatchId) -> Option<&Entry> {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.intake.batch == batch)
    }

    /// Find a batch's current entry for an atomic phase update.
    pub(crate) fn current_mut(&mut self, batch: BatchId) -> &mut Entry {
        self.entries
            .iter_mut()
            .rev()
            .find(|entry| entry.intake.batch == batch)
            .expect("known batch")
    }

    /// Iterate over the pending projection, keeping intake order.
    pub(crate) fn pending(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|entry| entry.phase == Phase::Pending)
    }
}

/// Check unique part identities and reject internal forward edges.
pub(crate) fn valid_parts(parts: &[PartInput]) -> bool {
    let ids: BTreeSet<_> = parts.iter().map(|p| p.head.id).collect();
    let mut prior = BTreeSet::new();
    !parts.is_empty()
        && ids.len() == parts.len()
        && parts.iter().all(|p| {
            let closed = p
                .parent
                .is_none_or(|parent| !ids.contains(&parent.id) || prior.contains(&parent));
            prior.insert(p.head);
            closed
        })
}

/// Require a fresh outside witness for every exact head and parent dependency.
pub(crate) fn exact_proof(intake: &Intake, reviewers: &Reviewers) -> bool {
    let IntakeProof::Exact(receipts) = &intake.proof else {
        return false;
    };
    receipts.len() == intake.parts.len()
        && intake.parts.iter().all(|part| {
            receipts
                .iter()
                .any(|r| r.part == *part && reviewers.admits(r.family, r.serving, r.witnessed))
        })
}

impl Model {
    /// Remember the initial frozen inventory, without granting intake or review credit.
    pub fn inventory(&mut self, intake: Intake) -> Result<(), Refusal> {
        let inventory = &mut self.campaign_mut()?.inventory;
        if let Some(current) = inventory.current(intake.batch) {
            return if current.intake.parts == intake.parts {
                Ok(())
            } else {
                Err(Refusal::Intake)
            };
        }
        if !valid_parts(&intake.parts)
            || inventory.entries.iter().any(|entry| {
                entry
                    .intake
                    .parts
                    .iter()
                    .any(|old| intake.parts.iter().any(|new| old.head.id == new.head.id))
            })
        {
            return Err(Refusal::Intake);
        }
        inventory.entries.push(Entry {
            intake,
            phase: Phase::Inventory,
            rebound: None,
        });
        Ok(())
    }

    /// Freeze the set of early inventoried batches eligible for the intake exception.
    pub fn seal_inventory(&mut self) -> Result<(), Refusal> {
        let inventory = &mut self.campaign_mut()?.inventory;
        if inventory.historical.is_none() {
            inventory.historical = Some(
                inventory
                    .entries
                    .iter()
                    .map(|entry| entry.intake.batch)
                    .collect(),
            );
        }
        Ok(())
    }

    /// Admit an inventoried batch. Held and dropped batches have their own transitions.
    pub fn admit(&mut self, intake: Intake) -> Result<(), Refusal> {
        let c = self.campaign_mut()?;
        let current = c.inventory.current(intake.batch).ok_or(Refusal::Intake)?;
        if current.phase == Phase::Pending && current.intake == intake {
            return Ok(());
        }
        if current.phase != Phase::Inventory
            || current.intake.parts != intake.parts
            || (!exact_proof(&intake, &c.config.reviewers)
                && !(intake.proof == IntakeProof::Historical
                    && c.inventory
                        .historical
                        .as_ref()
                        .is_some_and(|batches| batches.contains(&intake.batch))))
        {
            return Err(Refusal::Intake);
        }
        let current = c.inventory.current_mut(intake.batch);
        current.intake = intake;
        current.phase = Phase::Pending;
        Ok(())
    }

    /// Return the pending intake projection used by campaign freeze.
    pub fn pending_batches(&self) -> Result<Vec<BatchId>, Refusal> {
        Ok(self
            .campaign()?
            .inventory
            .pending()
            .map(|e| e.intake.batch)
            .collect())
    }
}
