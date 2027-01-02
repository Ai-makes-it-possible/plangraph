//! Shared memory safety boundary. Publication uses the central transport.
use crate::{validate, Capabilities, Envelope, Refusal, Validated};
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
pub(crate) use readback::not_held;
pub(crate) use readback::state_only;
pub use supersede::revision_slug;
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
    WritesDisabled,
    InvalidScope,
    /// A record at this key has no finished state; the slug.
    UnfinishedRecord(String),
    /// A current record at this slug is left out of reads because the check refuses it.
    Held,
}
/// The one text a refused write at a left-out slug carries.
pub const HELD_TEXT: &str = "record left out: the check refuses the record at this slug";

impl Error {
    /// The payload-free text a caller reads.
    pub fn label(&self) -> String {
        match self {
            Self::UnfinishedRecord(slug) => format!("unfinished record {slug}"),
            Self::Held => HELD_TEXT.into(),
            other => format!("{other:?}"),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt(pub String);
#[derive(Clone, Debug)]
pub struct Saved {
    pub envelope: Envelope,
    pub receipt: Receipt,
    pub superseded: bool,
}
/// A committed record whose saved state is missing or unreadable. It is no
/// fact; its key alone is closed to writes.
#[derive(Clone, Debug)]
pub struct Unfinished {
    pub envelope: Envelope,
    /// No state at all and a readable record: the identical remember finishes it.
    pub finishable: bool,
}
impl Unfinished {
    /// What recall calls it; the reader clears a key that cannot be shown.
    pub fn name(&self) -> String {
        match (self.envelope.kind.as_str(), self.envelope.slug.as_str()) {
            (_, "") => "one unfinished record with a key that cannot be shown".into(),
            (kind, slug) => format!("{kind}/{slug}"),
        }
    }
}
/// A current saved record that the secret or private-name check refuses. It is
/// left out whole; the others are read as they are.
#[derive(Clone, PartialEq, Eq)]
pub struct Held {
    pub kind: String,
    pub slug: String,
    shown: bool,
}
impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label())
    }
}
impl Held {
    /// A key that reads as a secret itself is never shown.
    pub fn new(kind: &str, slug: &str) -> Self {
        Self {
            kind: kind.into(),
            slug: slug.into(),
            shown: !crate::secret::contains(&format!("{kind}/{slug}")),
        }
    }
    /// The key is not to be shown, for another check refuses it.
    pub fn hidden(mut self) -> Self {
        self.shown = false;
        self
    }
    /// The only text any output uses for a held record.
    pub fn label(&self) -> String {
        if self.shown {
            format!("{}/{}", self.kind, self.slug)
        } else {
            "one record with a key that cannot be shown".into()
        }
    }
}
pub struct Snapshot {
    pub graph_commit: String,
    pub facts: Vec<Saved>,
    pub unfinished: Vec<Unfinished>,
    pub held: Vec<Held>,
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
    /// Write only the saved state of a record that is already there.
    fn finish(&mut self, fact: &Validated, if_graph_commit: &str) -> Result<Receipt, Error> {
        let _ = (fact, if_graph_commit);
        Err(Error::Unavailable)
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
}
/// `saved` holds only current facts; `superseded` holds earlier versions for history.
pub struct Recall<'a> {
    pub saved: Vec<Envelope>,
    pub superseded: Vec<Envelope>,
    pub unfinished: Vec<Unfinished>,
    /// The records left out of this read.
    pub held: Vec<Held>,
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
    left_out: Option<usize>,
}

impl<T: Transport> Memory<T> {
    /// Start a central-only session with an empty retained-blocked ledger.
    /// How many records the latest successful read left out; None before any read.
    pub fn left_out(&self) -> Option<usize> {
        self.left_out
    }

    /// Start a run that has read nothing yet.
    pub fn forget_left_out(&mut self) {
        self.left_out = None;
    }

    pub fn new(transport: T) -> Self {
        Self {
            transport,
            writes_enabled: true,
            blocked: vec![],
            local_copy: None,
            read_back: None,
            left_out: None,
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
            error.label()
        } else {
            format!("{} ({})", error.label(), steps.join(", "))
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

    /// Read verified facts and use the central copy only on a central transport outage.
    pub fn recall(&mut self, project: &str) -> Result<Recall<'_>, Error> {
        if !crate::slug_ok(project) || project.starts_with("routing-") {
            return Err(Error::InvalidScope);
        }
        self.forget_failure();
        let (snapshot, age) = match (self.transport.read(project), &self.local_copy) {
            (Err(Error::Outage), Some((directory, now)))
                if self.transport.supports_local_copy() =>
            {
                let (copy, age) = crate::local_copy::load(directory, project, *now)?;
                (copy, Some(age))
            }
            (result, _) => (result?, None),
        };
        self.left_out = Some(snapshot.held.len());
        let (superseded, saved): (Vec<_>, Vec<_>) = snapshot
            .facts
            .into_iter()
            .filter(|f| f.envelope.project == project)
            .partition(|f| f.superseded);
        Ok(Recall {
            saved: saved.into_iter().map(|f| f.envelope).collect(),
            superseded: superseded.into_iter().map(|f| f.envelope).collect(),
            unfinished: snapshot.unfinished,
            held: snapshot.held,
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
        self.forget_failure();
        let result = self.save(project, e, caps);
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

    fn save(&mut self, project: &str, e: &Envelope, caps: &Capabilities) -> Result<Receipt, Error> {
        if !crate::slug_ok(project) || project.starts_with("routing-") || e.project != project {
            return Err(Error::InvalidScope);
        }
        if !self.writes_enabled {
            return Err(Error::WritesDisabled);
        }
        let validated = validate(e, caps).map_err(Error::Refused)?;
        self.transport.preflight_write(e)?;
        self.publish(e, &validated, caps, true)
    }

    /// Conditional write with read-back. With `supersede`, a current fact with the
    /// same project and slug but other content is archived first (supersede.rs).
    fn publish(
        &mut self,
        e: &Envelope,
        validated: &Validated,
        caps: &Capabilities,
        supersede: bool,
    ) -> Result<Receipt, Error> {
        let mut archived = !supersede;
        let mut attempts = 0;
        while attempts < 3 {
            let before = self.transport.read(&e.project)?;
            not_held(&before.held, e)?;
            // Enforce idempotence here, not in the transport: an equal fact (including
            // its edges) skips the entire commit, including after unknown outcomes.
            if let Some(r) = matching(&before, e) {
                return Ok(r);
            }
            // Refused here, before anything else becomes history.
            let finishing = state_only(&before.unfinished, e)?;
            if !archived {
                archived = true;
                if let Some(current) = supersede::replaced(&before, e) {
                    self.archive(&current, e, caps)?;
                    continue; // re-read: the archive moved the graph commit
                }
            }
            attempts += 1;
            self.forget_failure();
            let written = if finishing {
                self.transport.finish(validated, &before.graph_commit)
            } else {
                self.transport.commit(validated, &before.graph_commit)
            };
            let receipt = match written {
                Ok(r) => Some(r),
                Err(Error::Conflict) => continue, // next attempt MUST re-read
                Err(Error::Unknown) => None,
                Err(e) => return Err(e),
            };
            let after = self.transport.read(&e.project)?;
            not_held(&after.held, e)?;
            let Some(verified) = matching(&after, e) else {
                self.read_back = Some("read-back: fact absent");
                return Err(Error::Unverified);
            };
            if receipt.as_ref().is_some_and(|r| r != &verified) {
                self.read_back = Some("read-back: other receipt");
                return Err(Error::Unverified);
            }
            return Ok(verified);
        }
        Err(Error::Conflict)
    }
}

#[cfg(test)]
#[path = "io_tests.rs"]
mod tests;
