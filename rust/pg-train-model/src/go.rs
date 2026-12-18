use super::*;

impl Model {
    /// Record the forge's current train PR head. A head movement invalidates a published row.
    pub fn observe_train_head(&mut self, train: u64, head: u64) -> Result<(), Refusal> {
        let pushed = self.pushed_mut(train)?;
        if pushed.observed_head != head {
            pushed.observed_head = head;
            pushed.go = None;
        }
        Ok(())
    }

    /// Record the newest workflow attempt known for this pushed train.
    pub fn observe_attempt(&mut self, binding: Binding, attempt: Attempt) -> Result<(), Refusal> {
        self.require_pushed_binding(binding)?;
        if let Some(c) = &mut self.campaign {
            let (owner, attempts) = c
                .attempts
                .entry(attempt.run)
                .or_insert((binding, BTreeSet::new()));
            if *owner != binding {
                return Err(Refusal::ReplayUnbound);
            }
            attempts.insert(attempt.number);
        }
        let pushed = self.pushed_mut(binding.train)?;
        if pushed.latest_attempt.is_none_or(|latest| latest < attempt) {
            pushed.latest_attempt = Some(attempt);
            pushed.suite = None;
        }
        Ok(())
    }

    /// Record a witnessed ACCEPT on this exact train delta.
    pub fn accept_delta(&mut self, binding: Binding, seat: u64) -> Result<(), Refusal> {
        self.require_pushed_binding(binding)?;
        self.claim_seat(seat, Subject::Delta(binding))
    }

    /// Publish a model row using replay, latest full-host suite evidence and the exact delta seat.
    pub fn publish_go(&mut self, evidence: Evidence) -> Result<GoRow, Refusal> {
        let binding = evidence.replay;
        let pushed = self.require_landable(binding)?;
        if evidence.suite.binding != binding {
            return Err(Refusal::SuiteUnbound);
        }
        if pushed.latest_attempt != Some(evidence.suite.attempt) {
            return Err(Refusal::AttemptStale);
        }
        if evidence.suite.verdict != SuiteVerdict::FullGreen {
            return Err(Refusal::Suite(evidence.suite.verdict));
        }
        if self.campaign.is_some() && pushed.suite != Some(evidence.suite) {
            return Err(Refusal::SuiteUnbound);
        }
        if self.seats.get(&evidence.delta_seat) != Some(&Subject::Delta(binding)) {
            return Err(Refusal::DeltaMissing);
        }

        let row = GoRow {
            binding,
            main: self.main,
            attempt: evidence.suite.attempt,
            delta_seat: evidence.delta_seat,
        };
        self.pushed_mut(binding.train)?.go = Some(row);
        Ok(row)
    }

    /// Recheck and consume the stored row in the same model transition as landing the train.
    pub fn land(&mut self, binding: Binding) -> Result<Vec<PartHead>, Refusal> {
        let pushed = self.require_landable(binding)?;
        let row = pushed.go.ok_or(Refusal::GoMissing)?;
        if row.main != self.main || Some(row.attempt) != pushed.latest_attempt {
            return Err(Refusal::GoStale);
        }

        let selected: Vec<_> = self
            .frozen(binding.train)?
            .parts
            .iter()
            .map(|part| part.head)
            .collect();
        self.advance_main(binding.base, binding.head)?;
        self.landed.extend(selected.iter().copied());
        self.queue.retain(|part| !self.landed.contains(&part.head));
        if let Some(c) = &mut self.campaign {
            c.inventory.settle(&selected);
            c.landed.insert(
                binding,
                c.audit.links.get(&binding).cloned().unwrap_or_default(),
            );
            c.repair.state = RepairState::Expired;
        }
        self.active = None;
        Ok(selected)
    }

    fn require_pushed_binding(&self, binding: Binding) -> Result<&Pushed, Refusal> {
        let pushed = self
            .frozen(binding.train)?
            .pushed
            .as_ref()
            .ok_or(Refusal::NotPushed)?;
        if pushed.binding != binding {
            return Err(Refusal::ReplayUnbound);
        }
        Ok(pushed)
    }

    fn require_landable(&self, binding: Binding) -> Result<&Pushed, Refusal> {
        let pushed = self.require_pushed_binding(binding)?;
        if pushed.observed_head != binding.head {
            return Err(Refusal::HeadMoved);
        }
        self.require_main(binding.base)?;
        self.require_current_parts(self.frozen(binding.train)?)?;
        self.require_campaign_promotion(binding)?;
        Ok(pushed)
    }

    fn pushed_mut(&mut self, train: u64) -> Result<&mut Pushed, Refusal> {
        self.frozen_mut(train)?
            .pushed
            .as_mut()
            .ok_or(Refusal::NotPushed)
    }
}

impl Model {
    /// Record the full-suite callback on the current pushed binding and latest attempt.
    pub fn record_suite(&mut self, suite: SuiteReceipt) -> Result<(), Refusal> {
        self.campaign()?;
        if suite.verdict == SuiteVerdict::DiagnosticGreen {
            return Err(Refusal::Suite(suite.verdict));
        }
        let binding = suite.binding;
        let pushed = self.require_pushed_binding(binding)?;
        if pushed.observed_head != binding.head {
            return Err(Refusal::HeadMoved);
        }
        if pushed.latest_attempt != Some(suite.attempt) {
            return Err(Refusal::AttemptStale);
        }
        if let Some(previous) = pushed.suite {
            return if previous == suite {
                Ok(())
            } else {
                Err(Refusal::ReplayConflict)
            };
        }
        self.pushed_mut(binding.train)?.suite = Some(suite);
        self.campaign_mut()?
            .suites
            .insert((binding, suite.attempt), suite);
        Ok(())
    }

    /// Admit only a recorded exact latest red result to campaign recovery.
    pub(crate) fn require_red(&self, suite: SuiteReceipt) -> Result<(), Refusal> {
        let pushed = self.require_pushed_binding(suite.binding)?;
        if pushed.observed_head != suite.binding.head {
            return Err(Refusal::HeadMoved);
        }
        if pushed.latest_attempt != Some(suite.attempt) {
            return Err(Refusal::AttemptStale);
        }
        if pushed.suite != Some(suite) || suite.verdict != SuiteVerdict::Red {
            return Err(Refusal::Recovery);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Slot {
    pub binding: Binding,
    pub scope: ScopeId,
    pub family: Family,
    pub version: u8,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Slots {
    pub seats: std::collections::BTreeMap<SeatId, Slot>,
    pub waits: std::collections::BTreeMap<(SeatId, u8), (u64, bool)>,
}

impl Slots {
    /// Check exact origin, scope and version, including votes recorded before displacement.
    pub fn current(&self, vote: &crate::Vote) -> bool {
        self.seats.get(&vote.seat).is_some_and(|s| {
            s.binding == vote.origin
                && s.scope == vote.scope
                && s.family == vote.family
                && s.version == vote.version
        })
    }

    /// Grant an unassigned seat once to a verified outside vote.
    pub fn claim(&mut self, vote: &crate::Vote) -> Result<(), Refusal> {
        if self.current(vote) {
            return Ok(());
        }
        if vote.version != 1 || self.seats.contains_key(&vote.seat) {
            return Err(Refusal::Slot);
        }
        self.seats.insert(
            vote.seat,
            Slot {
                binding: vote.origin,
                scope: vote.scope,
                family: vote.family,
                version: 1,
            },
        );
        Ok(())
    }
}

impl Model {
    /// Allocate a G5 seat to an independently eligible family on an exact scope.
    pub fn assign_review(
        &mut self,
        binding: Binding,
        scope: ScopeId,
        id: SeatId,
        family: Family,
    ) -> Result<(), Refusal> {
        self.require_candidate(binding)?;
        let c = self.campaign_mut()?;
        c.require_independent_family(binding, scope, family)?;
        let seats = &mut c.coverage.slots.seats;
        if !c.config.reviewers.admits(family, family, true)
            || seats.contains_key(&id)
            || seats
                .values()
                .any(|s| s.binding == binding && s.scope == scope && s.family == family)
        {
            return Err(Refusal::Slot);
        }
        seats.insert(
            id,
            Slot {
                binding,
                scope,
                family,
                version: 1,
            },
        );
        Ok(())
    }

    /// Store the first eligible U3 wake for a quota-displaced seat version.
    pub fn review_quota(&mut self, event: QuotaWait) -> Result<u64, Refusal> {
        self.require_candidate(event.binding)?;
        let c = self.campaign_mut()?;
        if ![Milestone::G2b, Milestone::U3]
            .iter()
            .all(|m| c.deployed.contains(m))
        {
            return Err(Refusal::Quota);
        }
        let slots = &mut c.coverage.slots;
        let seat = slots.seats.get(&event.seat).ok_or(Refusal::Slot)?;
        if seat.binding != event.binding
            || seat.scope != event.scope
            || seat.version != event.version
        {
            return Err(Refusal::Slot);
        }
        let next = event
            .resets
            .into_iter()
            .filter(|&t| t >= event.now)
            .min()
            .ok_or(Refusal::Quota)?;
        Ok(slots
            .waits
            .entry((event.seat, event.version))
            .or_insert((next, false))
            .0)
    }

    /// Wake each current seat version once after its earliest provider reset.
    pub fn wake_quota(&mut self, now: u64) -> Result<Vec<SeatId>, Refusal> {
        let slots = &mut self.campaign_mut()?.coverage.slots;
        let mut ready = Vec::new();
        for (&(id, version), (at, woken)) in &mut slots.waits {
            if now >= *at
                && !*woken
                && slots
                    .seats
                    .get(&id)
                    .is_some_and(|seat| seat.version == version)
            {
                ready.push(id);
                *woken = true;
            }
        }
        Ok(ready)
    }

    /// Advance a quota-displaced seat version and fence every displaced callback.
    pub fn reseat_review(
        &mut self,
        id: SeatId,
        version: u8,
        family: Family,
    ) -> Result<u8, Refusal> {
        let c = self.campaign()?;
        let previous = *c.coverage.slots.seats.get(&id).ok_or(Refusal::Slot)?;
        self.require_candidate(previous.binding)?;
        let c = self.campaign_mut()?;
        c.require_independent_family(previous.binding, previous.scope, family)?;
        if c.coverage
            .votes
            .get(&previous.scope)
            .is_some_and(|votes| votes.iter().any(|v| v.seat == id && v.version == version))
        {
            return Err(Refusal::Slot);
        }
        let slots = &mut c.coverage.slots;
        if previous.version != version
            || !c.config.reviewers.admits(family, family, true)
            || slots.seats.values().any(|s| {
                s.binding == previous.binding && s.scope == previous.scope && s.family == family
            })
        {
            return Err(Refusal::Slot);
        }
        if !slots
            .waits
            .get(&(id, version))
            .is_some_and(|(_, woken)| *woken)
        {
            return Err(Refusal::Quota);
        }
        let version = version.checked_add(1).ok_or(Refusal::Quota)?;
        slots.seats.insert(
            id,
            Slot {
                version,
                family,
                ..previous
            },
        );
        Ok(version)
    }
}
