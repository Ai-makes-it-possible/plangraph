//! Supersede: a later fact with the same project and slug replaces the current one,
//! and the earlier version stays readable as a superseded record (history).
//!
//! Same kind: the earlier version is copied to a revision slug and that copy is
//! flagged superseded, then the caller upserts the original identity. Changed kind:
//! the identities differ, so the earlier record itself is flagged superseded.
//! Every step reads back; an interrupted run repeats safely because the copy and
//! the flag are idempotent.
use super::{readback::same, Error, Memory, Saved, Snapshot, Transport};
use crate::{validate, Capabilities, Envelope, Refusal};

/// Revision slugs stay below 40 characters and carry no digits in their suffix:
/// worker-core redaction treats a 40+ character run of letters and digits as a
/// secret, which would refuse the archive and block the update.
const MAX_SLUG: usize = 39;
const SUFFIX_LETTERS: usize = 8;

/// The current fact `e` replaces: same project and slug, any kind, other content
/// or provenance. An old row without the later columns (version 0) is never one.
pub(crate) fn replaced(snapshot: &Snapshot, e: &Envelope) -> Option<Saved> {
    snapshot
        .facts
        .iter()
        .find(|f| {
            !f.superseded
                && f.envelope.project == e.project
                && f.envelope.slug == e.slug
                && !same(&f.envelope, e)
                && f.envelope.version != 0
        })
        .cloned()
}

/// Stable revision slug of one version: `<slug prefix>-rev-<8 letters a-p>` from
/// sha256(kind, content, source hash), at most 39 characters.
pub fn revision_slug(e: &Envelope) -> String {
    let joined = [e.kind.as_str(), &e.content, &e.source.hash].join("\0");
    let hash = crate::memory_file::content_hash(joined.as_bytes());
    let suffix = &hash[..SUFFIX_LETTERS];
    let room = MAX_SLUG - "-rev-".len() - SUFFIX_LETTERS;
    let prefix: String = e.slug.chars().take(room).collect();
    format!("{}-rev-{suffix}", prefix.trim_end_matches('-'))
}

fn find(snapshot: &Snapshot, e: &Envelope) -> Option<Saved> {
    snapshot
        .facts
        .iter()
        .find(|f| same(&f.envelope, e))
        .cloned()
}

/// Old rows (version 0) are read, never written over: refuses `e` when its own
/// record, or the revision copy of the fact it replaces there, holds one.
pub(crate) fn refuse_old_rows(snapshot: &Snapshot, e: &Envelope) -> Result<(), Refusal> {
    let at = |slug: &str| {
        snapshot.facts.iter().find(|f| {
            !f.superseded
                && f.envelope.project == e.project
                && f.envelope.kind == e.kind
                && f.envelope.slug == slug
        })
    };
    let old = |f: &Saved| f.envelope.version == 0;
    let Some(target) = at(&e.slug) else {
        return Ok(());
    };
    let copy = || at(&revision_slug(&target.envelope));
    if old(target) || (!same(&target.envelope, e) && copy().is_some_and(old)) {
        return Err(Refusal::UnsupportedVersion);
    }
    Ok(())
}

/// The record flagged before `next` replaces `current`: the fact itself, or for
/// the same kind its copy at the revision slug.
pub(super) fn history(current: &Saved, next: &Envelope) -> Envelope {
    let mut target = current.envelope.clone();
    if target.kind == next.kind {
        target.slug = revision_slug(&current.envelope);
    }
    target
}

/// A revision copy of this key that stands unflagged, left by a run that stopped
/// before its flag. Its slug follows from its own content, so one reading shows it.
pub(super) fn left_copy(snapshot: &Snapshot, e: &Envelope) -> Option<Envelope> {
    snapshot
        .facts
        .iter()
        .map(|f| &f.envelope)
        .find(|copy| {
            if copy.project != e.project || copy.slug == e.slug || !copy.slug.contains("-rev-") {
                return false;
            }
            let mut original = (*copy).clone();
            original.slug = e.slug.clone();
            revision_slug(&original) == copy.slug && stands(snapshot, copy)
        })
        .cloned()
}

/// Whether recall shows exactly `e` as current.
pub(super) fn stands(snapshot: &Snapshot, e: &Envelope) -> bool {
    find(snapshot, e).is_some_and(|f| !f.superseded && !f.unfinished())
}

/// What one step towards keeping a fact as history did.
pub(super) enum Kept {
    /// A record was written; the flag is still to come.
    Record,
    /// The fact or its revision copy was flagged.
    Flag,
    /// The revision copy was flagged before; the new fact may be written.
    Done,
}

impl<T: Transport> Memory<T> {
    /// At most one write towards `target` being flagged history before `next`,
    /// decided on `before`. What the next step has to flag is left in `due`: a
    /// revision copy that may stand unflagged, or a record just finished for it.
    pub(super) fn keep(
        &mut self,
        before: &Snapshot,
        target: Envelope,
        next: &Envelope,
        caps: &Capabilities,
        due: &mut Option<Envelope>,
    ) -> Result<Kept, Error> {
        let stood = stands(before, &target);
        let step = self.step(before, &target, caps);
        let left = match &step {
            Ok(Kept::Flag | Kept::Done) => false,
            // A refused write changed nothing.
            Err(Error::Conflict | Error::Refused(_)) => stood,
            _ => true,
        };
        // Only a revision copy has another slug than the fact it makes room for.
        let copy_left = left && target.slug != next.slug;
        if copy_left || matches!(step, Ok(Kept::Record)) {
            *due = Some(target);
        }
        step
    }

    /// Before the record of `e` is written over, a receipt from an earlier release
    /// has to name its own content. `true` after that write.
    pub(super) fn bind_over(&mut self, before: &Snapshot, e: &Envelope) -> Result<bool, Error> {
        let Some(over) = before.facts.iter().find(|f| {
            !f.unfinished()
                && f.envelope.project == e.project
                && f.envelope.kind == e.kind
                && f.envelope.slug == e.slug
                && f.envelope.content != e.content
        }) else {
            return Ok(false);
        };
        self.forget_failure();
        self.transport.bind_receipt(over, &before.graph_commit)
    }

    fn step(
        &mut self,
        before: &Snapshot,
        target: &Envelope,
        caps: &Capabilities,
    ) -> Result<Kept, Error> {
        // The flag is a state write with the fact's receipt: the record comes first.
        let Some(fact) = find(before, target).filter(|f| !f.unfinished()) else {
            let validated = validate(target, caps).map_err(Error::Refused)?;
            self.write(&validated, &before.graph_commit)?;
            return Ok(Kept::Record);
        };
        if fact.superseded {
            return Ok(Kept::Done);
        }
        self.forget_failure();
        match self.transport.mark_superseded(&fact, &before.graph_commit) {
            Ok(()) | Err(Error::Unknown) => {}
            Err(error) => return Err(error),
        }
        let after = self.transport.read(&target.project)?;
        match find(&after, target) {
            Some(f) if f.superseded => Ok(Kept::Flag),
            _ => {
                self.read_back = Some("archive: not flagged");
                Err(Error::Unverified)
            }
        }
    }
}

#[cfg(test)]
#[path = "supersede_tests.rs"]
mod tests;
