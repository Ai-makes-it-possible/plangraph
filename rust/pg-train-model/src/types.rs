/// A part identity and its exact head at registration.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct PartHead {
    pub id: u64,
    pub head: u64,
}

/// The latest full main run observed for its exact tip.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MainRun {
    pub order: u64,
    pub tip: u64,
    pub green: bool,
}

/// Opaque identities for one pushed train and its immutable replay inputs.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Binding {
    pub train: u64,
    pub base: u64,
    pub head: u64,
    pub tree: u64,
    pub manifest: u64,
}

/// The ordered forge identity of a workflow run and its retry.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Attempt {
    pub run: u64,
    pub number: u32,
}

/// The full-host producer's verdict, abstracted for the model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SuiteVerdict {
    FullGreen,
    DiagnosticGreen,
    MissingWindows,
    IncompleteShards,
    Red,
}

/// The model's projection of one verified full-host suite receipt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SuiteReceipt {
    pub binding: Binding,
    pub attempt: Attempt,
    pub verdict: SuiteVerdict,
}

/// Protected inputs supplied by the replay, suite and review actors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Evidence {
    pub replay: Binding,
    pub suite: SuiteReceipt,
    pub delta_seat: u64,
}

/// In-memory authorization for one model train.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GoRow {
    pub(crate) binding: Binding,
    pub(crate) main: MainRun,
    pub(crate) attempt: Attempt,
    pub(crate) delta_seat: u64,
}

impl GoRow {
    /// The train this row authorizes.
    pub fn binding(&self) -> Binding {
        self.binding
    }
}

/// Which guard prevented an actor from advancing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    SeatOwned,
    PartMoved,
    NoEligibleParts,
    TrainActive,
    TrainMissing,
    TrainMismatch,
    TrainIdUsed,
    MainNotGreen,
    StaleBase,
    AlreadyPushed,
    NotPushed,
    HeadMoved,
    AttemptStale,
    ReplayUnbound,
    SuiteUnbound,
    Suite(SuiteVerdict),
    DeltaMissing,
    GoMissing,
    GoStale,
    CampaignOnly,
    Pin,
    RepairInactive,
    RepairScope,
    RepairProof,
    RepairReview,
    CatchUpPending,
    CatchUpProof,
    Manifest,
    Gate,
    Coverage,
    AuditBlocked,
    Intake,
    Recovery,
    Rebind,
    Witness,
    Slot,
    Quota,
    ImportUnavailable,
    ReplayConflict,
}

use std::collections::BTreeSet;

/// Repository-local identity of the staging pin ref.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct PinRef(pub u64);

/// Repository-local managed ref identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ref(pub u64);

/// Phase-1 Keeper key identity.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Key(pub u64);

/// Independent reviewer family identity.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Family(pub u64);

/// Stable scope identity within an authoritative manifest.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ScopeId(pub u64);

/// Review seat or audit assignment identity.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SeatId(pub u64);

/// Independently witnessed review outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Verdict {
    Pass,
    RequestChanges,
}

/// Reviewers ineligible to count as outside families.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reviewers {
    pub writers: BTreeSet<Family>,
    pub excluded: BTreeSet<Family>,
}

impl Reviewers {
    /// Verify serving family and independence against the protected exclusions.
    pub(crate) fn admits(&self, family: Family, serving: Family, witnessed: bool) -> bool {
        witnessed
            && family == serving
            && !self.writers.contains(&family)
            && !self.excluded.contains(&family)
    }
}

/// An exact observation of the named staging pin.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pin {
    pub name: PinRef,
    pub tip: u64,
}

/// Protected settings pinned at campaign construction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CampaignConfig {
    pub pin: PinRef,
    pub pin_tip: u64,
    pub published: u64,
    pub alpha: Ref,
    pub beta: Ref,
    pub policy: u64,
    pub planner: u64,
    pub limits: u64,
    pub key: Key,
    pub card_digest: u64,
    pub write_set: BTreeSet<String>,
    pub reviewers: Reviewers,
    pub audit_seed: u64,
}

/// Exact authoritative planner output for one frozen candidate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Candidate {
    pub binding: Binding,
    pub pin: Pin,
    pub alpha: Ref,
    pub beta: Ref,
    pub policy: u64,
    pub planner: u64,
    pub limits: u64,
    pub parts: Vec<PartHead>,
}

/// Current forge state of the review-gate status context.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GateStatus {
    Missing,
    Failure,
    Success,
}

/// Output and forge status observations for one exact gate invocation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GateProof {
    pub binding: Binding,
    pub policy: u64,
    pub exit: u8,
    pub status_head: u64,
    pub status: GateStatus,
}

/// Quota wait for one assigned G5 seat and the provider reset observations.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuotaWait {
    pub binding: Binding,
    pub scope: ScopeId,
    pub seat: SeatId,
    pub version: u8,
    pub now: u64,
    pub resets: Vec<u64>,
}

/// Path class sampled by T2 and governed by the protected coverage revision.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum PathClass {
    Docs,
    Ordinary,
    Admission,
    Gate,
    Unknown,
    Integration,
}

/// Classified diff material that can raise the scope's tier.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Change {
    Docs,
    Source,
    Admission,
    MovedGate,
    DeletedGate,
    WeakenedGuard,
    EmbeddedSkill,
}

/// A declaration or contract classified from the candidate diff.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum TargetKind {
    AddedDeclaration,
    DeletedDeclaration,
    CommandArm,
    ConfigKey,
    SchemaPath,
}

/// One classified target and its path identity.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct TargetPath {
    pub target: u64,
    pub path: u64,
    pub kind: TargetKind,
}

/// Resolved pinned blob identities for a definition and its dependency paths.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TargetBlobs {
    pub target: u64,
    pub definition: Option<u64>,
    pub dependencies: std::collections::BTreeMap<u64, Option<u64>>,
}

/// Inputs of one review scope, including actual hunks and classified target bindings.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScopeInput {
    pub id: ScopeId,
    pub class: PathClass,
    pub changes: BTreeSet<Change>,
    pub integration: bool,
    pub patch: u64,
    pub hunks: Vec<u64>,
    pub criteria: Option<u64>,
    pub targets: BTreeSet<u64>,
}

/// Output of the trusted pin-bound planner, before deriving scope evidence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManifestInput {
    pub candidate: Candidate,
    pub scopes: Vec<ScopeInput>,
    pub classified: BTreeSet<TargetPath>,
    pub blobs: Vec<TargetBlobs>,
}

/// Immutable blind assignment, with the original campaign head and version.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AuditAssignment {
    pub id: SeatId,
    pub original: Binding,
    pub scope: ScopeId,
    pub class: PathClass,
    pub version: u8,
    pub family: Family,
    pub assigned_at: u64,
}

/// Witnessed answer to one exact assignment and seat version.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AuditReceipt {
    pub assignment: SeatId,
    pub original: Binding,
    pub version: u8,
    pub family: Family,
    pub serving: Family,
    pub witnessed: bool,
    pub verdict: Verdict,
    pub high: bool,
    pub at: u64,
}

/// Original effects of the answer, preserved even if replayed in a later window.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuditEffect {
    pub linked_active: Option<Binding>,
    pub linked_landed: BTreeSet<Binding>,
    pub escalated: bool,
}

/// Attended decision on a negative linked to the named candidate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Disposition {
    Dismissed,
    Fixed(Binding),
    Revert(crate::BatchId),
}

/// Source of an audit deferral.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitKind {
    Quota,
    Capacity,
}

/// Typed audit delay in model hours.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Wait {
    pub from: u64,
    pub to: u64,
    pub kind: WaitKind,
}

/// Canonical dependency digest represented as exact bindings to avoid modeled hash collisions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencyDigest(pub(crate) std::collections::BTreeMap<TargetPath, PinnedBlobs>);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PinnedBlobs {
    pub definition: u64,
    pub dependencies: Vec<(u64, u64)>,
}

/// Original patch, actual hunks and the separate dependency and criteria identities.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScopeEvidence {
    pub patch: u64,
    pub hunks: Vec<u64>,
    pub criteria: Option<u64>,
    pub dependency: Option<DependencyDigest>,
}

impl ScopeEvidence {
    /// Whether the receipt carries every required content identity.
    pub(crate) fn complete(&self) -> bool {
        !self.hunks.is_empty() && self.criteria.is_some() && self.dependency.is_some()
    }
}
