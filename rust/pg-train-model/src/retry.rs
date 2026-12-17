use super::*;
use crate::selection::{exact_proof, valid_parts};

/// Diagnostic evidence scoped to the exact latest full red result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Diagnosis {
    pub suite: SuiteReceipt,
    pub tested: Vec<BatchId>,
    pub culprit: BatchId,
}

/// Recovery committed for one full red result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Recovery {
    Dropped {
        batch: BatchId,
        held: Vec<BatchId>,
        strikes: u32,
    },
    Bisect {
        first: Vec<BatchId>,
        second: Vec<BatchId>,
    },
}

/// The committed event that reopened a key and held its descendants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DropEvent {
    Ci(SuiteReceipt),
    Audit(Binding),
}

/// Replacement of a complete held batch against a particular drop event.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Rebind {
    pub drop: DropEvent,
    pub replacement: Intake,
}

impl Inventory {
    /// Select a batch prefix without jumping an ordinary pending batch.
    pub fn select(&self, landed: &BTreeSet<PartHead>, cap: usize) -> Vec<Part> {
        let mut selected = Vec::new();
        let mut included = landed.clone();
        let intake = self
            .entries
            .iter()
            .filter(|e| matches!(e.phase, Phase::Pending | Phase::Inventory));
        for entry in intake.take(cap) {
            if entry.phase != Phase::Pending {
                break;
            }
            if !self.retry_prefix.is_empty() && !self.retry_prefix.contains(&entry.intake.batch) {
                break;
            }
            if entry
                .intake
                .parts
                .iter()
                .any(|part| !include(&mut included, part))
            {
                break;
            }
            selected.extend(entry.intake.parts.iter().map(|p| Part {
                head: p.head,
                parent: p.parent,
            }));
        }
        selected
    }

    /// List pending batches fully contained in the supplied exact frozen selection.
    fn selected<'a>(&'a self, frozen: &Frozen) -> Vec<&'a Entry> {
        self.pending()
            .filter(|entry| {
                entry
                    .intake
                    .parts
                    .iter()
                    .all(|p| frozen.parts.iter().any(|s| s.head == p.head))
            })
            .collect()
    }

    /// Check live membership and exact parent evidence through cut and settlement.
    pub fn contains(&self, part: &Part) -> bool {
        self.pending().any(|entry| {
            entry.intake.parts.contains(&PartInput {
                head: part.head,
                parent: part.parent,
            })
        })
    }

    /// Persist the settled selected batches and release the retry prefix as it lands.
    pub fn settle(&mut self, selected: &[PartHead]) {
        for entry in &mut self.entries {
            if entry.phase == Phase::Pending
                && entry
                    .intake
                    .parts
                    .iter()
                    .all(|p| selected.contains(&p.head))
            {
                entry.phase = Phase::Landed;
                self.retry_prefix.retain(|&id| id != entry.intake.batch);
            }
        }
    }

    /// Resolve the most recent verified replacement chain for an old exact parent.
    fn replacement(&self, mut head: PartHead) -> PartHead {
        while let Some(next) = self.replacements.get(&head) {
            head = *next;
        }
        head
    }
}

/// Extend dependency closure in exact-head order.
fn include(included: &mut BTreeSet<PartHead>, part: &PartInput) -> bool {
    part.parent.is_none_or(|parent| included.contains(&parent)) && included.insert(part.head)
}

impl Model {
    /// Read the retained old heads and exact drop event for a held descendant.
    pub fn held(&self, batch: BatchId) -> Result<Option<(DropEvent, Vec<PartInput>)>, Refusal> {
        Ok(self.campaign()?.inventory.current(batch).and_then(|entry| {
            if let Phase::Held(drop) = entry.phase {
                Some((drop, entry.intake.parts.clone()))
            } else {
                None
            }
        }))
    }

    /// Whether a dropped batch still has a reopened key awaiting readmission.
    pub fn is_reopened(&self, batch: BatchId) -> Result<bool, Refusal> {
        Ok(self
            .campaign()?
            .inventory
            .current(batch)
            .is_some_and(|e| matches!(e.phase, Phase::Dropped(_))))
    }

    /// Record an isolated red diagnostic on a dependency-closed sub-selection.
    pub fn record_diagnosis(&mut self, event: Diagnosis) -> Result<(), Refusal> {
        self.require_red(event.suite)?;
        let inventory = &self.campaign()?.inventory;
        let frozen = self.frozen(event.suite.binding.train)?;
        let selected = inventory.selected(frozen);
        let mut required = BTreeSet::new();
        let mut parents = BTreeSet::new();
        for entry in selected.iter().rev() {
            if entry.intake.batch == event.culprit
                || entry.intake.parts.iter().any(|p| parents.contains(&p.head))
            {
                required.insert(entry.intake.batch);
                parents.extend(entry.intake.parts.iter().filter_map(|p| p.parent));
            }
        }
        let isolated = selected
            .iter()
            .filter(|e| required.contains(&e.intake.batch))
            .map(|e| e.intake.batch);
        if required.is_empty() || !isolated.eq(event.tested.iter().copied()) {
            return Err(Refusal::Recovery);
        }
        let inventory = &mut self.campaign_mut()?.inventory;
        if !inventory.diagnoses.contains(&event) {
            inventory.diagnoses.push(event);
        }
        Ok(())
    }

    /// Commit a red bisection or reopen the culprit and hold its transitive descendants.
    pub fn recover_red(
        &mut self,
        suite: SuiteReceipt,
        culprit: Option<BatchId>,
    ) -> Result<Recovery, Refusal> {
        let inventory = &self.campaign()?.inventory;
        if let Some((_, recorded, recovery)) =
            inventory.recoveries.iter().find(|(s, _, _)| *s == suite)
        {
            return if *recorded == culprit {
                Ok(recovery.clone())
            } else {
                Err(Refusal::ReplayConflict)
            };
        }
        self.require_red(suite)?;
        let selected = inventory.selected(self.frozen(suite.binding.train)?);
        let ids: Vec<_> = selected.iter().map(|e| e.intake.batch).collect();
        let named = match culprit {
            Some(id)
                if ids.contains(&id)
                    && (ids.len() == 1
                        || inventory
                            .diagnoses
                            .iter()
                            .any(|d| d.suite == suite && d.culprit == id)) =>
            {
                Some(id)
            }
            Some(_) => return Err(Refusal::Recovery),
            None if ids.len() == 1 => Some(ids[0]),
            None => None,
        };
        let inventory = &mut self.campaign_mut()?.inventory;
        let recovery = if let Some(id) = named {
            let held = inventory.drop_and_hold(id, DropEvent::Ci(suite));
            let strikes = inventory.strikes.entry(id).or_default();
            *strikes += 1;
            Recovery::Dropped {
                batch: id,
                held,
                strikes: *strikes,
            }
        } else {
            let selected: Vec<_> = ids
                .iter()
                .map(|id| inventory.current(*id).expect("selected"))
                .collect();
            let cut = split(&selected).ok_or(Refusal::Recovery)?;
            inventory.retry_prefix = ids[..cut].to_vec();
            Recovery::Bisect {
                first: ids[..cut].to_vec(),
                second: ids[cut..].to_vec(),
            }
        };
        inventory
            .recoveries
            .push((suite, culprit, recovery.clone()));
        self.active = None;
        Ok(recovery)
    }

    /// Readmit a repaired culprit at the tail using fresh outside proof.
    pub fn readmit(&mut self, drop: DropEvent, replacement: Intake) -> Result<(), Refusal> {
        self.replace_held(drop, replacement, false)
    }

    /// Release the complete held batch after all changed external parents are verified landed.
    pub fn rebind(&mut self, event: Rebind) -> Result<(), Refusal> {
        self.replace_held(event.drop, event.replacement, true)
    }

    /// Validate replay, freshness and lineage before publishing any replacement entry.
    fn replace_held(
        &mut self,
        drop: DropEvent,
        replacement: Intake,
        held: bool,
    ) -> Result<(), Refusal> {
        let c = self.campaign()?;
        let phase = if held {
            Phase::Held(drop)
        } else {
            Phase::Dropped(drop)
        };
        if c.inventory
            .entries
            .iter()
            .any(|e| e.rebound == Some(drop) && e.intake == replacement)
        {
            return Ok(());
        }
        let original = c
            .inventory
            .current(replacement.batch)
            .filter(|e| e.phase == phase)
            .ok_or(Refusal::Rebind)?;
        let old = &original.intake.parts;
        let new = &replacement.parts;
        if !exact_proof(&replacement, &c.config.reviewers) {
            return Err(Refusal::Intake);
        }
        if !valid_parts(new)
            || old.len() != new.len()
            || old.iter().zip(new).any(|(a, b)| {
                a.head.id != b.head.id
                    || c.inventory
                        .entries
                        .iter()
                        .any(|e| e.intake.parts.iter().any(|p| p.head == b.head))
            })
        {
            return Err(Refusal::Rebind);
        }
        let internal: BTreeMap<_, _> = old.iter().zip(new).map(|(a, b)| (a.head, b.head)).collect();
        for (before, after) in old.iter().zip(new) {
            let expected = before.parent.map(|parent| {
                internal
                    .get(&parent)
                    .copied()
                    .unwrap_or_else(|| c.inventory.replacement(parent))
            });
            let internal_parent = expected.is_some_and(|p| internal.values().any(|new| *new == p));
            if after.parent != expected
                || (!internal_parent && expected.is_some_and(|p| !self.landed.contains(&p)))
            {
                return Err(Refusal::Rebind);
            }
        }
        let inventory = &mut self.campaign_mut()?.inventory;
        inventory.replacements.extend(internal);
        inventory.entries.push(Entry {
            intake: replacement,
            phase: Phase::Pending,
            rebound: Some(drop),
        });
        Ok(())
    }
}

impl Inventory {
    /// Remove the culprit and whole descendant batches before another freeze can see them.
    fn drop_and_hold(&mut self, culprit: BatchId, event: DropEvent) -> Vec<BatchId> {
        let dropped = self.current_mut(culprit);
        dropped.phase = Phase::Dropped(event);
        let mut affected: BTreeSet<_> = dropped.intake.parts.iter().map(|p| p.head).collect();
        let mut held = Vec::new();
        loop {
            let before = held.len();
            for entry in &mut self.entries {
                if matches!(entry.phase, Phase::Pending | Phase::Inventory)
                    && entry
                        .intake
                        .parts
                        .iter()
                        .any(|p| p.parent.is_some_and(|parent| affected.contains(&parent)))
                {
                    entry.phase = Phase::Held(event);
                    held.push(entry.intake.batch);
                    affected.extend(entry.intake.parts.iter().map(|p| p.head));
                }
            }
            if before == held.len() {
                break;
            }
        }
        self.retry_prefix
            .retain(|id| *id != culprit && !held.contains(id));
        held
    }
}

/// Choose a balanced stack boundary, or the floor-half prefix of a single stack.
fn split(entries: &[&Entry]) -> Option<usize> {
    let mut owners = BTreeMap::new();
    let mut edges = Vec::new();
    let mut sizes = vec![0];
    for (i, entry) in entries.iter().enumerate() {
        for part in &entry.intake.parts {
            if let Some(parent) = part.parent.and_then(|p| owners.get(&p)) {
                edges.push((*parent, i));
            }
            owners.insert(part.head, i);
        }
        sizes.push(sizes[i] + entry.intake.parts.len());
    }
    let total = *sizes.last()?;
    let cuts = 1..entries.len();
    cuts.clone()
        .filter(|cut| !edges.iter().any(|(start, end)| start < cut && end >= cut))
        .min_by_key(|&cut| sizes[cut].abs_diff(total - sizes[cut]))
        .or_else(|| cuts.clone().rfind(|&cut| sizes[cut] <= total / 2))
        .or_else(|| cuts.into_iter().next())
}

impl Model {
    /// Reopen the named batch affected by a negative on the active candidate.
    pub(crate) fn revert_audit_candidate(
        &mut self,
        binding: Binding,
        batch: BatchId,
    ) -> Result<(), Refusal> {
        let frozen = self.frozen(binding.train)?;
        if frozen.candidate != Some(binding)
            || !self
                .campaign()?
                .inventory
                .selected(frozen)
                .iter()
                .any(|e| e.intake.batch == batch)
        {
            return Err(Refusal::Recovery);
        }
        self.campaign_mut()?
            .inventory
            .drop_and_hold(batch, DropEvent::Audit(binding));
        self.active = None;
        Ok(())
    }
}
