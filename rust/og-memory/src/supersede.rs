//! Supersede: a later fact with the same project and slug replaces the current one,
//! and the earlier version stays readable as a superseded record (history).
//!
//! Same kind: the earlier version is copied to a revision slug and that copy is
//! flagged superseded, then the caller upserts the original identity. Changed kind:
//! the identities differ, so the earlier record itself is flagged superseded.
//! Every step reads back; an interrupted run repeats safely because the copy and
//! the flag are idempotent.
use super::{
    readback::{matching, same},
    Error, Memory, Receipt, Saved, Snapshot, Transport,
};
use crate::{validate, Capabilities, Envelope, Refusal, Validated};
use serde_json::{json, Value};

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
/// sha256(project, kind, slug, content, source hash), at most 39 characters.
pub fn revision_slug(e: &Envelope) -> String {
    let key = [&e.project, &e.kind, &e.slug];
    let version = [&e.content, &e.source.hash];
    name(&e.slug, &[key.as_slice(), &version].concat())
}

/// The readable prefix of `slug` and the hash of `parts`.
fn name(slug: &str, parts: &[&String]) -> String {
    let joined: Vec<&str> = parts.iter().map(|p| p.as_str()).collect();
    let hash = crate::memory_file::content_hash(joined.join("\0").as_bytes());
    let suffix = &hash[..SUFFIX_LETTERS];
    let room = MAX_SLUG - "-rev-".len() - SUFFIX_LETTERS;
    let prefix: String = slug.chars().take(room).collect();
    format!("{}-rev-{suffix}", prefix.trim_end_matches('-'))
}

/// The copy `target` of `original` under the name a released version gave it,
/// which left the key out: looked up once before a new copy is written.
fn released_copy(snapshot: &Snapshot, target: &Envelope, original: &str) -> Option<Saved> {
    if target.slug == original {
        return None;
    }
    let mut old = target.clone();
    old.slug = name(original, &[&old.kind, &old.content, &old.source.hash]);
    find(snapshot, &old)
}

/// What the receipt of a revision copy says of its original: the full key and
/// the version.
fn mark_of(original: &Envelope) -> Value {
    json!({"project":original.project,"kind":original.kind,"slug":original.slug,
        "version":revision_slug(original)})
}

/// `receipt` with the mark of a revision copy, when `fact` is one.
pub(crate) fn marked(receipt: String, fact: &Validated) -> String {
    let Some(mark) = &fact.revision_of else {
        return receipt;
    };
    let mut value: Value = serde_json::from_str(&receipt).unwrap_or_default();
    if !value.is_object() {
        value = json!({ "revision": receipt });
    }
    value["revision_of"] = mark.clone();
    value.to_string()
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
fn history(current: &Saved, next: &Envelope) -> Envelope {
    let mut target = current.envelope.clone();
    if target.kind == next.kind {
        target.slug = revision_slug(&current.envelope);
    }
    target
}

/// A revision copy of this key that stands unflagged, left by a run that stopped
/// before its flag. The slug computed from a record's own content only says where
/// to look: the record is the copy only when its receipt names this key.
fn left_copy(snapshot: &Snapshot, e: &Envelope) -> Result<Option<Envelope>, Error> {
    let original = |copy: &Envelope| Envelope {
        slug: e.slug.clone(),
        ..copy.clone()
    };
    let at_computed_slug = |f: &&Saved| {
        let copy = &f.envelope;
        copy.project == e.project
            && copy.slug != e.slug
            && revision_slug(&original(copy)) == copy.slug
            && stands(snapshot, copy)
    };
    let Some(found) = snapshot.facts.iter().find(at_computed_slug) else {
        return Ok(None);
    };
    let receipt: Value = serde_json::from_str(&found.receipt.0).unwrap_or_default();
    if receipt["revision_of"] == mark_of(&original(&found.envelope)) {
        return Ok(Some(found.envelope.clone()));
    }
    Err(Error::UnprovenCopy {
        slug: e.slug.clone(),
        copy: found.envelope.slug.clone(),
    })
}

/// What a write of a fact comes to on one reading, after any left copy.
pub(crate) enum Next<H> {
    Held(H),
    Saved(Receipt),
    /// Write it, after this record became history.
    Write(Option<Envelope>),
}

/// A left copy to flag first, and what follows it.
pub(crate) type Choice<H> = (Option<Envelope>, Result<Next<H>, Error>);

/// The one decision of `remember`, an import and its dry run. Nothing is written.
pub(crate) fn choose<H>(
    snapshot: &Snapshot,
    e: &Envelope,
    held: fn(&Snapshot, &Envelope) -> Option<H>,
) -> Result<Choice<H>, Error> {
    // Looked for before every early way out below.
    let copy = left_copy(snapshot, e)?;
    let next = || {
        if let Some(why) = held(snapshot, e) {
            return Ok(Next::Held(why));
        }
        // Idempotence is decided here, not in the transport: an equal fact,
        // edges included, skips the whole commit, also after unknown outcomes.
        if let Some(receipt) = matching(snapshot, e) {
            return Ok(Next::Saved(receipt));
        }
        refuse_old_rows(snapshot, e).map_err(Error::Refused)?;
        let current = replaced(snapshot, e);
        Ok(Next::Write(current.map(|current| history(&current, e))))
    };
    Ok((copy, next()))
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
    /// decided on `before`. A revision copy that may stand unflagged is left in
    /// `due` for the next step.
    pub(super) fn keep(
        &mut self,
        before: &Snapshot,
        target: Envelope,
        next: &Envelope,
        caps: &Capabilities,
        due: &mut Option<Envelope>,
    ) -> Result<Kept, Error> {
        let stood = stands(before, &target);
        let step = self.step(before, &target, next, caps);
        let left = match &step {
            Ok(Kept::Flag | Kept::Done) => false,
            // A refused write changed nothing.
            Err(Error::Conflict | Error::Refused(_)) => stood,
            _ => true,
        };
        // Only a revision copy has another slug than the fact it makes room for.
        let copy_left = left && target.slug != next.slug;
        if copy_left {
            *due = Some(target);
        }
        step
    }

    /// Before a released history record is used again with other content, its
    /// flag is bound to the old content, so that a failed state write cannot
    /// leave it on the new record. `true` after that write.
    pub(super) fn bind_over(&mut self, before: &Snapshot, e: &Envelope) -> Result<bool, Error> {
        // Only a released receipt is flagged and unconfirmed at once.
        let Some(over) = before.facts.iter().find(|f| {
            f.superseded
                && f.unfinished()
                && f.envelope.project == e.project
                && f.envelope.kind == e.kind
                && f.envelope.slug == e.slug
                && !same(&f.envelope, e)
        }) else {
            return Ok(false);
        };
        self.forget_failure();
        self.transport.mark_superseded(over, &before.graph_commit)?;
        Ok(true)
    }

    fn step(
        &mut self,
        before: &Snapshot,
        target: &Envelope,
        next: &Envelope,
        caps: &Capabilities,
    ) -> Result<Kept, Error> {
        // Only a missing record is written first. One that is there takes its flag
        // as its next state write, so no stop leaves it saved and unflagged.
        let found = find(before, target);
        let Some(fact) = found.or_else(|| released_copy(before, target, &next.slug)) else {
            let mut validated = validate(target, caps).map_err(Error::Refused)?;
            if target.slug != next.slug {
                let mut original = target.clone();
                original.slug = next.slug.clone();
                validated.revision_of = Some(mark_of(&original));
            }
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
        match find(&after, &fact.envelope) {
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
