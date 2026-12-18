use super::*;

/// Outside vote attached to an immutable origin and a particular serving seat version.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Vote {
    pub origin: Binding,
    pub scope: ScopeId,
    pub family: Family,
    pub serving: Family,
    pub seat: SeatId,
    pub version: u8,
    pub witnessed: bool,
    pub verdict: Verdict,
    pub evidence: ScopeEvidence,
}

/// Reason a scope still needs a seat.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Gap {
    MissingEvidence,
    FreshIntegration,
    FamilyExcluded,
    ChangedScope,
    StrictCoverage,
    NoReceipt,
}

/// Exhaustive coverage result for a scope under the current protected policy.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScopeReport {
    pub scope: ScopeId,
    pub reused: BTreeSet<Family>,
    pub current: BTreeSet<Family>,
    pub missing: usize,
    pub gap: Option<Gap>,
    pub negative: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Scope {
    pub input: ScopeInput,
    pub evidence: ScopeEvidence,
}

impl Scope {
    /// Integration coverage can only be earned on this exact binding.
    pub fn integration(&self) -> bool {
        self.input.integration || self.input.class == PathClass::Integration
    }

    /// Match scope, grouping and content across base movement and coverage revisions.
    pub fn compatible(&self, old: &Self) -> bool {
        !self.integration()
            && !old.integration()
            && self.evidence.complete()
            && self.evidence == old.evidence
            && self.input.id == old.input.id
            && self.input.class == old.input.class
    }

    /// Compute the current coverage threshold for joined and ordinary votes alike.
    fn required(&self, audit: &Audit) -> usize {
        if self.required_for_audit() || audit.strict(self.input.class) {
            2
        } else {
            1
        }
    }

    /// Strict scopes already require two families and need no sampled ordinary audit.
    pub fn required_for_audit(&self) -> bool {
        self.integration()
            || matches!(
                self.input.class,
                PathClass::Admission | PathClass::Gate | PathClass::Unknown
            )
            || self
                .input
                .changes
                .iter()
                .any(|change| !matches!(change, Change::Docs | Change::Source))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Manifest {
    pub candidate: Candidate,
    pub scopes: BTreeMap<ScopeId, Scope>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Coverage {
    pub manifests: BTreeMap<Binding, Manifest>,
    pub votes: BTreeMap<ScopeId, Vec<Vote>>,
    pub slots: Slots,
    pub(crate) imports: BTreeMap<u64, (Binding, ImportRow, ImportOutcome)>,
}

impl ManifestInput {
    /// Derive evidence regardless of whether a large-range integration scan is curtailed.
    pub(crate) fn derive(self) -> Result<Manifest, Refusal> {
        let mut blobs = BTreeMap::new();
        for row in self.blobs {
            if blobs.insert(row.target, row).is_some() {
                return Err(Refusal::Manifest);
            }
        }
        let mut scopes = BTreeMap::new();
        for mut input in self.scopes {
            input.hunks.sort_unstable();
            input.hunks.dedup();
            let dependencies = self
                .classified
                .iter()
                .filter(|p| input.targets.contains(&p.target))
                .map(|row| {
                    let target = blobs.get(&row.target)?;
                    let dependencies = target
                        .dependencies
                        .iter()
                        .map(|(&path, &blob)| Some((path, blob?)))
                        .collect::<Option<Vec<_>>>()?;
                    Some((
                        *row,
                        PinnedBlobs {
                            definition: target.definition?,
                            dependencies,
                        },
                    ))
                })
                .collect::<Option<BTreeMap<_, _>>>();
            let dependency = dependencies
                .filter(|rows| {
                    !rows.is_empty()
                        && rows.keys().map(|row| row.target).collect::<BTreeSet<_>>()
                            == input.targets
                })
                .map(DependencyDigest);
            let evidence = ScopeEvidence {
                patch: input.patch,
                hunks: input.hunks.clone(),
                criteria: input.criteria,
                dependency,
            };
            if scopes.insert(input.id, Scope { input, evidence }).is_some() {
                return Err(Refusal::Manifest);
            }
        }
        if scopes.is_empty() {
            Err(Refusal::Manifest)
        } else {
            Ok(Manifest {
                candidate: self.candidate,
                scopes,
            })
        }
    }
}

impl Campaign {
    /// Resolve an exact scope from the retained manifest history.
    pub(crate) fn scope(&self, binding: Binding, scope: ScopeId) -> Result<&Scope, Refusal> {
        self.coverage
            .manifests
            .get(&binding)
            .and_then(|m| m.scopes.get(&scope))
            .ok_or(Refusal::Manifest)
    }

    /// Evaluate distinct current and compatible outside families and explain every gap.
    fn report(&self, binding: Binding, scope: &Scope) -> ScopeReport {
        let mut row = ScopeReport {
            scope: scope.input.id,
            reused: BTreeSet::new(),
            current: BTreeSet::new(),
            missing: 0,
            gap: None,
            negative: false,
        };
        let (mut changed, mut excluded) = (false, false);
        for vote in self.coverage.votes.get(&row.scope).into_iter().flatten() {
            let exact = vote.origin == binding;
            let old = self
                .scope(vote.origin, vote.scope)
                .expect("verified origin");
            if !exact && !scope.compatible(old) {
                changed = true;
                continue;
            }
            if !self
                .config
                .reviewers
                .admits(vote.family, vote.serving, vote.witnessed)
            {
                excluded = true;
                continue;
            }
            if !self.coverage.slots.current(vote) {
                continue;
            }
            if vote.verdict == Verdict::RequestChanges {
                row.negative = true;
                continue;
            }
            if exact {
                row.current.insert(vote.family);
            } else {
                row.reused.insert(vote.family);
            }
        }
        row.reused.retain(|family| !row.current.contains(family));
        row.missing = scope
            .required(&self.audit)
            .saturating_sub(row.current.len() + row.reused.len());
        if row.missing != 0 {
            row.gap = Some(if !scope.evidence.complete() {
                Gap::MissingEvidence
            } else if excluded {
                Gap::FamilyExcluded
            } else if scope.integration() {
                Gap::FreshIntegration
            } else if !row.current.is_empty() || !row.reused.is_empty() {
                Gap::StrictCoverage
            } else if changed {
                Gap::ChangedScope
            } else {
                Gap::NoReceipt
            });
        }
        row
    }

    /// Refuse a G5 family already represented by compatible or current evidence.
    pub(crate) fn require_independent_family(
        &self,
        binding: Binding,
        scope: ScopeId,
        family: Family,
    ) -> Result<(), Refusal> {
        let report = self.report(binding, self.scope(binding, scope)?);
        if report.reused.contains(&family) || report.current.contains(&family) {
            return Err(Refusal::Slot);
        }
        Ok(())
    }

    /// Verify coverage of each scope before the shared promotion guard succeeds.
    pub(crate) fn require_coverage(
        &self,
        binding: Binding,
        manifest: &Manifest,
    ) -> Result<(), Refusal> {
        if manifest.scopes.values().any(|s| {
            let row = self.report(binding, s);
            row.negative || row.missing != 0
        }) {
            return Err(Refusal::Coverage);
        }
        Ok(())
    }
}

impl Model {
    /// Return the live protected coverage revision.
    pub fn policy_revision(&self) -> Result<u64, Refusal> {
        Ok(self.campaign()?.config.policy)
    }

    /// Observe a newer protected revision and its current outside-family exclusions.
    pub fn set_review_policy(
        &mut self,
        revision: u64,
        reviewers: Reviewers,
    ) -> Result<(), Refusal> {
        let c = self.campaign_mut()?;
        if revision == c.config.policy && reviewers == c.config.reviewers {
            return Ok(());
        }
        if revision <= c.config.policy {
            return Err(Refusal::Manifest);
        }
        c.config.policy = revision;
        c.config.reviewers = reviewers;
        Ok(())
    }

    /// Expose the planner-derived content identity of one scope.
    pub fn scope_evidence(
        &self,
        binding: Binding,
        scope: ScopeId,
    ) -> Result<&ScopeEvidence, Refusal> {
        Ok(&self.campaign()?.scope(binding, scope)?.evidence)
    }

    /// Report usable votes and the reason for every seat deficit.
    pub fn reuse_report(&self, binding: Binding) -> Result<Vec<ScopeReport>, Refusal> {
        let c = self.campaign()?;
        Ok(c.coverage
            .manifests
            .get(&binding)
            .ok_or(Refusal::Manifest)?
            .scopes
            .values()
            .map(|scope| c.report(binding, scope))
            .collect())
    }

    /// Record one exact witnessed vote on a valid current seat version.
    pub fn record_vote(&mut self, vote: Vote) -> Result<(), Refusal> {
        let c = self.campaign_mut()?;
        let scope = c.scope(vote.origin, vote.scope)?;
        if !scope.evidence.complete()
            || scope.evidence != vote.evidence
            || !c
                .config
                .reviewers
                .admits(vote.family, vote.serving, vote.witnessed)
        {
            return Err(Refusal::Witness);
        }
        c.coverage.slots.claim(&vote)?;
        let votes = c.coverage.votes.entry(vote.scope).or_default();
        if let Some(prior) = votes
            .iter()
            .find(|v| v.seat == vote.seat && v.version == vote.version)
        {
            return if prior == &vote {
                Ok(())
            } else {
                Err(Refusal::ReplayConflict)
            };
        }
        votes.push(vote);
        Ok(())
    }
}

impl Model {
    /// Bind the exact frozen prefix to the deployed planner's immutable manifest.
    pub fn bind_manifest(&mut self, input: ManifestInput) -> Result<(), Refusal> {
        let candidate = &input.candidate;
        let binding = candidate.binding;
        let frozen = self.frozen(binding.train)?;
        let c = self.campaign()?;
        let fields_match = candidate.pin == c.repair.pin
            && candidate.policy == c.config.policy
            && candidate.alpha == c.config.alpha
            && candidate.beta == c.config.beta
            && candidate.planner == c.config.planner
            && candidate.limits == c.config.limits;
        if !fields_match
            || binding.base != self.tip
            || binding.base != frozen.base
            || binding.head == binding.base
            || !candidate
                .parts
                .iter()
                .copied()
                .eq(frozen.parts.iter().map(|part| part.head))
            || c.coverage
                .manifests
                .keys()
                .any(|b| b.head == binding.head && *b != binding)
            || frozen.candidate.is_some_and(|b| b != binding)
        {
            return Err(Refusal::Manifest);
        }
        self.require_current_parts(frozen)?;
        let manifest = input.derive()?;
        if let Some(previous) = c.coverage.manifests.get(&binding) {
            return if frozen.candidate == Some(binding) && previous == &manifest {
                Ok(())
            } else {
                Err(Refusal::ReplayConflict)
            };
        }
        let c = self.campaign_mut()?;
        c.audit.inherit(&manifest, &c.coverage.manifests);
        c.coverage.manifests.insert(binding, manifest);
        self.frozen_mut(binding.train)?.candidate = Some(binding);
        Ok(())
    }
}
