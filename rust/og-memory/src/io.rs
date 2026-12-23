//! Shared memory safety boundary. Publication uses the central transport.
use crate::{validate, Capabilities, Envelope, Refusal, Validated};
use std::convert::Infallible;
#[path = "ledger.rs"]
mod ledger;
#[cfg(any(test, feature = "mock"))]
#[path = "mock_transport.rs"]
mod mock_transport;
#[path = "readback.rs"]
mod readback;
#[path = "supersede.rs"]
mod supersede;
pub use ledger::Blocked;
use ledger::{BLOCKED_LIMIT, INVALID_SCOPE};
#[cfg(any(test, feature = "mock"))]
pub use mock_transport::MockTransport;
use readback::matching;
pub use supersede::revision_slug;
use supersede::{history, left_copy, stands, Kept};
pub(crate) use supersede::{refuse_old_rows, replaced};
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Refused(Refusal),
    Outage,
    /// Terminal refusal: this transport does not support publication; do not retry.
    Unavailable,
    Conflict,
    Unknown,
    /// Verification failed after a possible upstream commit; this is not a rollback.
    Unverified,
    /// Record committed; follow-up failed. Never retry this publication.
    PartialPublication {
        commit: String,
        cause: Box<Error>,
    },
    /// The revision copy at `slug` may stand unflagged, shown as current beside
    /// the fact it copies.
    UnflaggedCopy {
        slug: String,
        cause: Box<Error>,
    },
    WritesDisabled,
    InvalidScope,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt(pub String);
#[derive(Clone, Debug)]
pub struct Saved {
    pub envelope: Envelope,
    pub receipt: Receipt,
    pub superseded: bool,
}
impl Saved {
    /// A committed record whose state write is missing. It has no receipt and is
    /// not saved, but every write of its key must still see it.
    pub fn unfinished(&self) -> bool {
        self.receipt.0.is_empty()
    }
}
pub struct Snapshot {
    pub graph_commit: String,
    pub facts: Vec<Saved>,
}
/// Implementations must atomically upsert nodes AND edges, preserving provenance,
/// scoped by (project, kind, slug). A 412 is Conflict and has no effect.
/// Unknown means the request may have committed; never automatically replay it.
pub trait Transport {
    /// Check transport-specific publication restrictions before reads or mutations.
    fn preflight_write(&self, _fact: &Envelope) -> Result<(), Error> {
        Ok(())
    }
    /// Whether this reader uses the central graph stored by the CLI baseline pull.
    fn supports_local_copy(&self) -> bool {
        false
    }
    /// Step and answer class of the latest failed exchange since the last call.
    fn take_failure(&mut self) -> Option<String> {
        None
    }
    fn read(&mut self, project: &str) -> Result<Snapshot, Error>;
    fn commit(&mut self, fact: &Validated, if_graph_commit: &str) -> Result<Receipt, Error>;
    /// Flag one saved fact superseded, keeping its record and receipt. Same
    /// precondition and Unknown rules as `commit`; a transport without it refuses.
    fn mark_superseded(&mut self, fact: &Saved, if_graph_commit: &str) -> Result<(), Error> {
        let _ = (fact, if_graph_commit);
        Err(Error::Unavailable)
    }
    /// Make a receipt stored by an earlier release name its fact's version and
    /// content, so that a write over the record cannot take it along. Same
    /// precondition as `commit`; `false` when there was nothing to do.
    fn bind_receipt(&mut self, _fact: &Saved, _if_graph_commit: &str) -> Result<bool, Error> {
        Ok(false)
    }
}
/// `saved` holds only current facts; `superseded` holds earlier versions for history.
pub struct Recall<'a> {
    pub saved: Vec<Envelope>,
    pub superseded: Vec<Envelope>,
    /// Committed but not saved: never shown, checked before an import writes.
    pub unfinished: Vec<Envelope>,
    pub graph_commit: String,
    pub retained_blocked: Vec<&'a Blocked>,
    pub stale: bool,
    pub stale_age_seconds: Option<u64>,
}
pub struct Memory<T> {
    pub transport: T,
    pub writes_enabled: bool,
    blocked: Vec<Blocked>,
    local_copy: Option<(std::path::PathBuf, u64)>,
    read_back: Option<&'static str>,
}

impl<T: Transport> Memory<T> {
    /// Start a central-only session with an empty retained-blocked ledger.
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            writes_enabled: true,
            blocked: vec![],
            local_copy: None,
            read_back: None,
        }
    }

    /// `error` with the step and answer class behind it; payload-free.
    pub fn reason(&mut self, error: &Error) -> String {
        let steps: Vec<_> = self
            .transport
            .take_failure()
            .into_iter()
            .chain(self.read_back.take().map(str::to_owned))
            .collect();
        if steps.is_empty() {
            format!("{error:?}")
        } else {
            format!("{error:?} ({})", steps.join(", "))
        }
    }

    /// Drop what an earlier operation or a retried attempt left behind.
    fn forget_failure(&mut self) {
        self.transport.take_failure();
        self.read_back = None;
    }

    /// Enable CLI recall fallback for this instance, with the current Unix time.
    pub fn set_local_copy(&mut self, directory: std::path::PathBuf, now: u64) {
        self.local_copy = Some((directory, now));
    }

    /// One reading of `project`, with its age when it comes from the central copy.
    pub(crate) fn reading(&mut self, project: &str) -> Result<(Snapshot, Option<u64>), Error> {
        if !crate::slug_ok(project) || project.starts_with("routing-") {
            return Err(Error::InvalidScope);
        }
        self.forget_failure();
        match (self.transport.read(project), &self.local_copy) {
            (Err(Error::Outage), Some((directory, now)))
                if self.transport.supports_local_copy() =>
            {
                let (copy, age) = crate::local_copy::load(directory, project, *now)?;
                Ok((copy, Some(age)))
            }
            (result, _) => Ok((result?, None)),
        }
    }

    /// Read verified facts and use the central copy only on a central transport outage.
    pub fn recall(&mut self, project: &str) -> Result<Recall<'_>, Error> {
        let (snapshot, age) = self.reading(project)?;
        let (unfinished, facts): (Vec<_>, Vec<_>) = snapshot
            .facts
            .into_iter()
            .filter(|f| f.envelope.project == project)
            .partition(Saved::unfinished);
        let (superseded, saved): (Vec<_>, Vec<_>) = facts.into_iter().partition(|f| f.superseded);
        Ok(Recall {
            saved: saved.into_iter().map(|f| f.envelope).collect(),
            superseded: superseded.into_iter().map(|f| f.envelope).collect(),
            unfinished: unfinished.into_iter().map(|f| f.envelope).collect(),
            graph_commit: snapshot.graph_commit,
            retained_blocked: self
                .blocked
                .iter()
                .filter(|b| b.project == project)
                .collect(),
            stale: age.is_some(),
            stale_age_seconds: age,
        })
    }

    pub fn remember(
        &mut self,
        project: &str,
        e: &Envelope,
        caps: &Capabilities,
    ) -> Result<Receipt, Error> {
        match self.remember_unless(project, e, caps, |_, _| None::<Infallible>)? {
            Ok((receipt, _)) => Ok(receipt),
            Err(never) => match never {},
        }
    }

    /// `remember`, stopped by `held` on whichever reading a write would be decided
    /// on. A written fact comes with whether an earlier one became history.
    pub(crate) fn remember_unless<H>(
        &mut self,
        project: &str,
        e: &Envelope,
        caps: &Capabilities,
        held: fn(&Snapshot, &Envelope) -> Option<H>,
    ) -> Result<Result<(Receipt, bool), H>, Error> {
        self.forget_failure();
        let result = self.save(project, e, caps, held);
        if let Err(ref reason) = result {
            // Retain only sanitized reasons, never caller payloads or receipts.
            if self.blocked.len() == BLOCKED_LIMIT {
                self.blocked.remove(0);
            }
            self.blocked.push(Blocked {
                project: if crate::slug_ok(&e.project) && !e.project.starts_with("routing-") {
                    e.project.clone()
                } else {
                    INVALID_SCOPE.to_owned()
                },
                reason: ledger::reason(reason),
            });
        }
        result
    }

    fn save<H>(
        &mut self,
        project: &str,
        e: &Envelope,
        caps: &Capabilities,
        held: fn(&Snapshot, &Envelope) -> Option<H>,
    ) -> Result<Result<(Receipt, bool), H>, Error> {
        if !crate::slug_ok(project) || project.starts_with("routing-") || e.project != project {
            return Err(Error::InvalidScope);
        }
        if !self.writes_enabled {
            return Err(Error::WritesDisabled);
        }
        let validated = validate(e, caps).map_err(Error::Refused)?;
        self.transport.preflight_write(e)?;
        self.publish(&validated, caps, held)
    }

    /// Publish, naming a revision copy this call could not leave flagged.
    fn publish<H>(
        &mut self,
        validated: &Validated,
        caps: &Capabilities,
        held: fn(&Snapshot, &Envelope) -> Option<H>,
    ) -> Result<Result<(Receipt, bool), H>, Error> {
        let mut unflagged = None;
        let result = self.decide(validated, caps, held, &mut unflagged);
        result.map_err(|cause| match unflagged {
            // Under another slug than the fact's own, it is a revision copy.
            Some(copy) if copy.slug != validated.envelope().slug => Error::UnflaggedCopy {
                slug: copy.slug,
                cause: Box::new(cause),
            },
            _ => cause,
        })
    }

    /// Each write is decided on one reading and carries its graph commit; after a
    /// write or a refused precondition the decision starts again from a fresh
    /// reading. Other content at the same slug is kept as history first.
    fn decide<H>(
        &mut self,
        validated: &Validated,
        caps: &Capabilities,
        held: fn(&Snapshot, &Envelope) -> Option<H>,
        unflagged: &mut Option<Envelope>,
    ) -> Result<Result<(Receipt, bool), H>, Error> {
        let e = validated.envelope();
        let (mut conflicts, mut superseded) = (0, false);
        while conflicts < 3 {
            let before = self.transport.read(&e.project)?;
            // What this call still has to flag comes before anything is decided anew.
            let mut due = unflagged.take().filter(|c| stands(&before, c));
            let mut replacing = false;
            if due.is_none() {
                if let Some(why) = held(&before, e) {
                    return Ok(Err(why));
                }
                // Enforce idempotence here, not in the transport: an equal fact (including
                // its edges) skips the entire commit, including after unknown outcomes.
                if let Some(r) = matching(&before, e) {
                    return Ok(Ok((r, superseded)));
                }
                refuse_old_rows(&before, e).map_err(Error::Refused)?;
                due = left_copy(&before, e)
                    .or_else(|| replaced(&before, e).map(|current| history(&current, e)));
                replacing = due.is_some();
            }
            if let Some(target) = due {
                match self.keep(&before, target, e, caps, unflagged) {
                    Ok(Kept::Done) => {}
                    Ok(Kept::Record) => continue,
                    Ok(Kept::Flag) => {
                        superseded = true;
                        continue;
                    }
                    Err(Error::Conflict) => {
                        conflicts += 1;
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
            match self.bind_over(&before, e) {
                Ok(false) => {}
                Ok(true) => continue,
                Err(Error::Conflict) => {
                    conflicts += 1;
                    continue;
                }
                Err(error) => return Err(error),
            }
            match self.write(validated, &before.graph_commit) {
                Ok(r) => return Ok(Ok((r, superseded || replacing))),
                Err(Error::Conflict) => conflicts += 1,
                Err(error) => return Err(error),
            }
        }
        Err(Error::Conflict)
    }

    /// One record write on the reading at `commit`, proven by read-back.
    fn write(&mut self, validated: &Validated, commit: &str) -> Result<Receipt, Error> {
        let e = validated.envelope();
        self.forget_failure();
        let receipt = match self.transport.commit(validated, commit) {
            Ok(r) => Some(r),
            Err(Error::Unknown) => None,
            Err(error) => return Err(error),
        };
        let after = self.transport.read(&e.project)?;
        let Some(verified) = matching(&after, e) else {
            self.read_back = Some("read-back: fact absent");
            return Err(Error::Unverified);
        };
        if receipt.as_ref().is_some_and(|r| r != &verified) {
            self.read_back = Some("read-back: other receipt");
            return Err(Error::Unverified);
        }
        Ok(verified)
    }
}

#[cfg(test)]
#[path = "io_tests.rs"]
mod tests;
