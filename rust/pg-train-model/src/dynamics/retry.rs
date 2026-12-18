//! A red train is cut into retry groups (rule 3.52 (8)): at stack boundaries, or at a dependency-closed
//! prefix when it is one stack. Retry groups keep their own size and run before ordinary selection (D-6102).
use super::*;

/// Parts in train order, grouped by the root of their stack inside the set.
fn stacks(m: &Model, parts: &[PartId]) -> Vec<Vec<PartId>> {
    let root = |mut p: PartId| {
        while let Some(q) = m.parts[p as usize]
            .spec
            .parent
            .filter(|q| parts.contains(q))
        {
            p = q;
        }
        p
    };
    let mut out: Vec<(PartId, Vec<PartId>)> = Vec::new();
    for &p in parts {
        let r = root(p);
        match out.iter_mut().find(|s| s.0 == r) {
            Some(s) => s.1.push(p),
            None => out.push((r, vec![p])),
        }
    }
    out.into_iter().map(|s| s.1).collect()
}

/// Cut at the first most balanced stack boundary, or at the floor-half prefix of one stack.
pub(crate) fn halve(m: &Model, parts: &[PartId]) -> Vec<Vec<PartId>> {
    if parts.len() < 2 {
        return Vec::new();
    }
    let stacks = stacks(m, parts);
    if stacks.len() < 2 {
        let half = parts.len() / 2;
        return vec![parts[..half].to_vec(), parts[half..].to_vec()];
    }
    let (cut, _) = stacks[..stacks.len() - 1]
        .iter()
        .enumerate()
        .scan(0, |prefix, (i, stack)| {
            *prefix += stack.len();
            Some((i + 1, prefix.abs_diff(parts.len() - *prefix)))
        })
        .min_by_key(|&(_, imbalance)| imbalance)
        .expect("multiple stacks have a boundary");
    vec![stacks[..cut].concat(), stacks[cut..].concat()]
}

impl Model {
    /// Evict the culprit and keep descendants out of selection and retry until their parents land.
    fn hold_after_eviction(&mut self, culprit: PartId) -> Vec<PartId> {
        let family = self.with_descendants(culprit, &self.order);
        self.release(&[culprit], Status::Dropped);
        for &p in &family[1..] {
            let part = &mut self.parts[p as usize];
            if matches!(
                part.status,
                Status::Ready | Status::Held | Status::InTrain(_)
            ) {
                part.status = Status::Held;
            }
        }
        for group in &mut self.groups {
            group.parts.retain(|p| !family.contains(p));
        }
        self.groups.retain(|group| !group.parts.is_empty());
        family
    }

    /// A red train evicts a named culprit, holds its descendants, and retries the rest as one group.
    /// Without a culprit, split the train or evict its only part. Two red rounds in a lineage escalate once.
    pub(crate) fn red(&mut self, train: TrainId, culprit: Option<PartId>) -> Outcome {
        let t = &mut self.trains[train as usize];
        if t.ci == Ci::Running {
            t.red_rounds += 1;
        }
        t.ci = Ci::Red;
        t.closed = true;
        let (parts, kind, rounds) = (t.parts.clone(), t.kind, t.red_rounds);
        let (lineage, round) = match kind {
            Kind::Retry { lineage, round } => (lineage, round),
            _ => {
                self.lineages += 1;
                self.runs.push((self.lineages, 0, parts.len() as u8));
                (self.lineages, 0)
            }
        };
        self.discard_specs(Some(train));
        let culprit = culprit.or(match parts.as_slice() {
            [only] => Some(*only),
            _ => None,
        });
        let groups = match culprit {
            Some(c) => {
                let out = self.hold_after_eviction(c);
                let rest: Vec<PartId> =
                    parts.iter().copied().filter(|p| !out.contains(p)).collect();
                if rest.is_empty() {
                    vec![]
                } else {
                    vec![rest]
                }
            }
            None => halve(self, &parts),
        };
        let count = groups.len();
        for parts in &groups {
            self.release(parts, Status::Held);
        }
        let next = groups.into_iter().map(|parts| Group {
            lineage,
            round: round + 1,
            parts,
        });
        self.groups.splice(0..0, next.collect::<Vec<_>>());
        self.cascade_drops();
        let escalated = rounds + round >= 2 && self.escalated.insert(lineage);
        Outcome::Red {
            groups: count,
            escalated,
        }
    }

    pub(crate) fn start_retry(&mut self) -> Result<Outcome, Denied> {
        if self.live_retry() || self.live_ordinary() || self.live_spec() || self.groups.is_empty() {
            return Err(Denied::Phase);
        }
        // A held child waits for its parent's verified outcome: a legacy settlement verifies nothing.
        let parts = &self.groups[0].parts;
        let waiting = parts.iter().any(|&p| self.parent_ok(p, parts).is_err());
        if waiting {
            return Err(Denied::Dependency);
        }
        let g = self.groups.remove(0);
        let id = self.trains.len() as TrainId;
        self.release(&g.parts, Status::InTrain(id));
        if let Some(r) = self.runs.iter_mut().find(|r| r.0 == g.lineage) {
            r.1 += 1;
        }
        let kind = Kind::Retry {
            lineage: g.lineage,
            round: g.round,
        };
        self.trains
            .push(Train::new(kind, g.parts, self.main).started());
        Ok(Outcome::Train(id))
    }
}
