use super::*;

const DEADLINE: u64 = 48;
const DEFERRAL: u64 = 24;
const RESEATS: usize = 2;

#[derive(Clone, Debug)]
struct Assignment {
    versions: Vec<AuditAssignment>,
    waited: u64,
    waits: Vec<Wait>,
    expired: bool,
    answer: Option<(AuditReceipt, AuditEffect)>,
}

impl Assignment {
    /// Read the serving slot while retaining the original immutable assignment.
    fn current(&self) -> AuditAssignment {
        *self
            .versions
            .last()
            .expect("assignment created with a seat")
    }

    /// Deadline is anchored to the original assignment across all seat versions.
    fn deadline(&self) -> u64 {
        self.current()
            .assigned_at
            .saturating_add(DEADLINE + self.waited)
    }

    /// Timing for admissions that can only happen before settlement.
    fn pending_at(&self, now: u64) -> bool {
        !self.expired
            && self.answer.is_none()
            && now >= self.current().assigned_at
            && now <= self.deadline()
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Audit {
    assignments: BTreeMap<SeatId, Assignment>,
    sampled: BTreeMap<Binding, Vec<AuditAssignment>>,
    pub links: BTreeMap<Binding, BTreeMap<SeatId, u8>>,
    clean: BTreeMap<PathClass, usize>,
    strict: BTreeSet<PathClass>,
    repairs: BTreeSet<(Binding, ScopeId)>,
    dispositions: BTreeMap<(SeatId, Binding), Disposition>,
}

impl Audit {
    /// Read current escalations without changing scope criteria or assignment provenance.
    pub fn strict(&self, class: PathClass) -> bool {
        self.strict.contains(&class)
    }

    /// Link a compatible replacement to the original sampled scope and current seat version.
    pub fn inherit(&mut self, manifest: &Manifest, history: &BTreeMap<Binding, Manifest>) {
        let binding = manifest.candidate.binding;
        let inherited = self
            .assignments
            .iter()
            .filter_map(|(&id, entry)| {
                let original = entry.versions[0];
                let old = &history
                    .get(&original.original)?
                    .scopes
                    .get(&original.scope)?;
                let new = manifest.scopes.get(&original.scope)?;
                new.compatible(old).then_some((id, entry.current().version))
            })
            .collect::<BTreeMap<_, _>>();
        self.links.entry(binding).or_default().extend(inherited);
    }

    /// Whether an unresolved negative currently holds this linked candidate.
    pub fn blocked(&self, binding: Binding) -> bool {
        self.links
            .get(&binding)
            .into_iter()
            .flat_map(BTreeMap::keys)
            .any(|id| {
                self.assignments[id]
                    .answer
                    .as_ref()
                    .is_some_and(|(answer, _)| {
                        answer.verdict == Verdict::RequestChanges
                            && !self.dispositions.contains_key(&(*id, binding))
                    })
            })
    }

    /// Sample after enough completed clean assignments to qualify for the lower rate.
    fn rate(&self, class: PathClass) -> u8 {
        if self.clean.get(&class).copied().unwrap_or(0) >= 30 {
            5
        } else {
            10
        }
    }
}

/// Stable seeded draw with no inputs from review votes or their outcomes.
fn draw(mut key: u64) -> u64 {
    key = (key ^ (key >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    key = (key ^ (key >> 27)).wrapping_mul(0x94d049bb133111eb);
    key ^ (key >> 31)
}

impl Model {
    /// Draw blind audit assignments with a stable replay for the same manifest.
    pub fn sample_audits(
        &mut self,
        binding: Binding,
        now: u64,
        pool: &[Family],
    ) -> Result<Vec<AuditAssignment>, Refusal> {
        if let Some(saved) = self.campaign()?.audit.sampled.get(&binding) {
            return Ok(saved.clone());
        }
        self.require_candidate(binding)?;
        let c = self.campaign_mut()?;
        let families: Vec<_> = pool
            .iter()
            .copied()
            .filter(|f| c.config.reviewers.admits(*f, *f, true))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if families.is_empty() {
            return Err(Refusal::Witness);
        }
        let links = c.audit.links.get(&binding).cloned().unwrap_or_default();
        let already: BTreeSet<_> = links
            .keys()
            .map(|id| c.audit.assignments[id].current().scope)
            .collect();
        let mut assigned = Vec::new();
        for scope in c.coverage.manifests[&binding].scopes.values() {
            let (id, class) = (scope.input.id, scope.input.class);
            let draw_key = draw(c.config.audit_seed ^ binding.head.rotate_left(13) ^ id.0);
            if already.contains(&id)
                || scope.required_for_audit()
                || draw_key % 100 >= u64::from(c.audit.rate(class))
            {
                continue;
            }
            let seat = SeatId(c.audit.assignments.len() as u64 + 1);
            let assignment = AuditAssignment {
                id: seat,
                original: binding,
                scope: id,
                class,
                version: 1,
                family: families[(draw(draw_key) % families.len() as u64) as usize],
                assigned_at: now,
            };
            c.audit.assignments.insert(
                seat,
                Assignment {
                    versions: vec![assignment],
                    waited: 0,
                    waits: Vec::new(),
                    expired: false,
                    answer: None,
                },
            );
            c.audit
                .links
                .entry(binding)
                .or_default()
                .insert(seat, assignment.version);
            assigned.push(assignment);
        }
        c.audit.sampled.insert(binding, assigned.clone());
        Ok(assigned)
    }

    /// Apply a current-seat receipt to the active and landed candidates linked at arrival.
    pub fn observe_audit(&mut self, receipt: AuditReceipt) -> Result<AuditEffect, Refusal> {
        let active = self.active.as_ref().and_then(|f| f.candidate);
        let c = self.campaign_mut()?;
        let audit = &mut c.audit;
        let entry = audit
            .assignments
            .get(&receipt.assignment)
            .ok_or(Refusal::Slot)?;
        let current = entry.current();
        if current.version != receipt.version
            || current.original != receipt.original
            || current.family != receipt.family
        {
            return Err(Refusal::Slot);
        }
        if let Some((saved, outcome)) = &entry.answer {
            return if *saved == receipt {
                Ok(outcome.clone())
            } else {
                Err(Refusal::ReplayConflict)
            };
        }
        if !entry.pending_at(receipt.at) {
            return Err(Refusal::Quota);
        }
        if !c
            .config
            .reviewers
            .admits(receipt.family, receipt.serving, receipt.witnessed)
            || (receipt.high && receipt.verdict != Verdict::RequestChanges)
        {
            return Err(Refusal::Witness);
        }
        let linked = |binding: &Binding| {
            audit
                .links
                .get(binding)
                .is_some_and(|ids| ids.get(&receipt.assignment) == Some(&receipt.version))
        };
        let linked_active = active.filter(linked);
        let linked_landed: BTreeSet<_> = c.landed.keys().copied().filter(linked).collect();
        // Promotion rechecks these tiers against the existing manifest and gate.
        let escalated = receipt.high && audit.strict.insert(current.class);
        if receipt.verdict == Verdict::Pass {
            *audit.clean.entry(current.class).or_default() += 1;
        } else {
            audit.repairs.extend(
                linked_landed
                    .iter()
                    .map(|&binding| (binding, current.scope)),
            );
        }
        let effect = AuditEffect {
            linked_active,
            linked_landed,
            escalated,
        };
        audit
            .assignments
            .get_mut(&receipt.assignment)
            .expect("checked")
            .answer = Some((receipt, effect.clone()));
        Ok(effect)
    }

    /// Record an attended disposition for an exact linked finding.
    pub fn dispose_audit(
        &mut self,
        id: SeatId,
        binding: Binding,
        decision: Disposition,
    ) -> Result<(), Refusal> {
        let c = self.campaign()?;
        if let Some(saved) = c.audit.dispositions.get(&(id, binding)) {
            return if *saved == decision {
                Ok(())
            } else {
                Err(Refusal::ReplayConflict)
            };
        }
        let audit = &c.audit;
        if !audit
            .links
            .get(&binding)
            .is_some_and(|ids| ids.contains_key(&id))
            || !audit
                .assignments
                .get(&id)
                .and_then(|a| a.answer.as_ref())
                .is_some_and(|(receipt, _)| receipt.verdict == Verdict::RequestChanges)
        {
            return Err(Refusal::AuditBlocked);
        }
        match decision {
            Disposition::Dismissed => {}
            Disposition::Fixed(replacement) => {
                let scope = audit.assignments[&id].current().scope;
                self.require_candidate(replacement)?;
                if replacement == binding
                    || c.scope(replacement, scope)?
                        .compatible(c.scope(binding, scope)?)
                {
                    return Err(Refusal::AuditBlocked);
                }
            }
            Disposition::Revert(batch) => self.revert_audit_candidate(binding, batch)?,
        }
        self.campaign_mut()?
            .audit
            .dispositions
            .insert((id, binding), decision);
        Ok(())
    }

    /// Record and return audit assignments whose deadlines have passed.
    pub fn expire_audits(&mut self, now: u64) -> Result<Vec<SeatId>, Refusal> {
        let mut expired = Vec::new();
        for (&id, assignment) in &mut self.campaign_mut()?.audit.assignments {
            if !assignment.expired && assignment.answer.is_none() && now > assignment.deadline() {
                assignment.expired = true;
                expired.push(id);
            }
        }
        Ok(expired)
    }

    /// Extend a pending deadline by the measured typed wait, up to the lifetime cap.
    pub fn defer_audit(&mut self, id: SeatId, wait: Wait) -> Result<(), Refusal> {
        let assignment = self
            .campaign_mut()?
            .audit
            .assignments
            .get_mut(&id)
            .ok_or(Refusal::Slot)?;
        if assignment.waits.contains(&wait) {
            return Ok(());
        }
        let duration = wait
            .to
            .checked_sub(wait.from)
            .filter(|&d| d > 0)
            .ok_or(Refusal::Quota)?;
        if !assignment.pending_at(wait.from)
            || duration > DEFERRAL - assignment.waited
            || assignment.waits.last().is_some_and(|w| w.to > wait.from)
        {
            return Err(Refusal::Quota);
        }
        assignment.waited += duration;
        assignment.waits.push(wait);
        Ok(())
    }

    /// Replace an uncompleted audit seat without resetting its original deadline.
    pub fn reseat_audit(
        &mut self,
        id: SeatId,
        version: u8,
        family: Family,
        now: u64,
    ) -> Result<AuditAssignment, Refusal> {
        let c = self.campaign_mut()?;
        let assignment = c.audit.assignments.get_mut(&id).ok_or(Refusal::Slot)?;
        let current = assignment.current();
        if version != current.version
            || family == current.family
            || !c.config.reviewers.admits(family, family, true)
        {
            return Err(Refusal::Slot);
        }
        if !assignment.pending_at(now) || assignment.versions.len() > RESEATS {
            return Err(Refusal::Quota);
        }
        let next = AuditAssignment {
            version: version + 1,
            family,
            ..current
        };
        assignment.versions.push(next);
        for links in c.audit.links.values_mut() {
            if let Some(version) = links.get_mut(&id) {
                *version = next.version;
            }
        }
        Ok(next)
    }

    /// Current blind sample percentage for the original path class.
    pub fn audit_rate(&self, class: PathClass) -> Result<u8, Refusal> {
        Ok(self.campaign()?.audit.rate(class))
    }

    /// Count replay-safe clean receipts for the class.
    pub fn clean_audits(&self, class: PathClass) -> Result<usize, Refusal> {
        Ok(self
            .campaign()?
            .audit
            .clean
            .get(&class)
            .copied()
            .unwrap_or(0))
    }

    /// Return exactly the landed candidates and scopes for which an audit opened repairs.
    pub fn audit_repairs(&self) -> Result<BTreeSet<(Binding, ScopeId)>, Refusal> {
        Ok(self.campaign()?.audit.repairs.clone())
    }

    /// Count the protected path classes escalated by a confirmed HIGH.
    pub fn escalations(&self) -> Result<usize, Refusal> {
        Ok(self.campaign()?.audit.strict.len())
    }
}
