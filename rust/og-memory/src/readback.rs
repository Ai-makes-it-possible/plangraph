//! Equality checks used to reconcile committed facts without replaying writes.
use super::{Envelope, Error, Receipt, Snapshot, Unfinished};
use crate::io::Held;

/// A write is refused, before anything is archived or written, when its slug is
/// that of a left-out current record under any kind: a replacement could not tell.
pub(crate) fn not_held(held: &[Held], e: &Envelope) -> Result<(), Error> {
    if held.iter().any(|h| h.slug == e.slug) {
        return Err(Error::Held);
    }
    Ok(())
}

pub(super) fn matching(snapshot: &Snapshot, e: &Envelope) -> Option<Receipt> {
    snapshot
        .facts
        .iter()
        .find(|f| !f.superseded && !f.receipt.0.is_empty() && same(&f.envelope, e))
        .map(|f| f.receipt.clone())
}

pub(super) fn same(a: &Envelope, b: &Envelope) -> bool {
    a.version == b.version
        && a.project == b.project
        && a.kind == b.kind
        && a.slug == b.slug
        && a.content == b.content
        && a.actor == b.actor
        && a.source.r#type == b.source.r#type
        && a.source.path == b.source.path
        && a.source.hash == b.source.hash
        && a.relations.len() == b.relations.len()
        && a.relations
            .iter()
            .zip(&b.relations)
            .all(|(a, b)| a.edge == b.edge && a.target_slug == b.target_slug)
}

/// Whether writing `e` only has to write the state of the record at its key. Any
/// other unfinished record there refuses the write. A record without an actor is
/// never given a state alone: its identical remember writes it again.
pub(crate) fn state_only(unfinished: &[Unfinished], e: &Envelope) -> Result<bool, Error> {
    let Some(found) = unfinished.iter().find(|u| {
        u.envelope.project == e.project && u.envelope.kind == e.kind && u.envelope.slug == e.slug
    }) else {
        return Ok(false);
    };
    let unnamed = found.envelope.actor.is_empty();
    let mut held = found.envelope.clone();
    if unnamed {
        held.actor.clone_from(&e.actor);
    }
    if !found.finishable || !same(&held, e) {
        return Err(Error::UnfinishedRecord(e.slug.clone()));
    }
    Ok(!unnamed)
}
