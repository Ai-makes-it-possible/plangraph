//! Equality checks used to reconcile committed facts without replaying writes.
use super::{Envelope, Error, Receipt, Snapshot, Unfinished};

/// A write to a key that is left out of reads is refused by its safe name. Only
/// this key is looked at; other held records do not matter.
pub(crate) fn not_held(snapshot: &Snapshot, e: &Envelope) -> Result<(), Error> {
    match snapshot
        .held
        .iter()
        .find(|h| h.kind == e.kind && h.slug == e.slug)
    {
        Some(h) => Err(Error::Held(h.name.clone())),
        None => Ok(()),
    }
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
