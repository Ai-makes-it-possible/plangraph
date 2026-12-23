//! Loss-accounted import of Claude auto-memory files through the one verified
//! writer (`Memory::remember`). Every input ends verified, duplicate or
//! retained-blocked with a reason; originals are only read, never changed.
use crate::{
    io::{choose, Choice, Error, Memory, Next, Snapshot, Transport},
    memory_file, validate, Capabilities, Envelope, Refusal, Source,
};
use serde::Serialize;
use std::collections::BTreeMap;

pub const SOURCE_TYPE: &str = "claude-auto-memory";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Verified,
    Duplicate,
    #[serde(rename = "retained-blocked")]
    Blocked,
    /// Dry and offline runs: would be written by a real import.
    WouldWrite,
}

/// One manifest line. Never holds file content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<String>,
    /// True when this input replaced an earlier current fact with the same slug.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub supersedes: bool,
}
impl Entry {
    pub fn blocked(file: &str, reason: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            slug: None,
            kind: None,
            hash: None,
            status: Status::Blocked,
            reason: Some(reason.into()),
            receipt: None,
            supersedes: false,
        }
    }
    fn of(file: &str, e: &Envelope, status: Status) -> Self {
        Self {
            slug: Some(e.slug.clone()),
            kind: Some(e.kind.clone()),
            hash: Some(e.source.hash.clone()),
            status,
            reason: None,
            ..Self::blocked(file, "")
        }
    }
    fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }
    /// A transport or verification failure, as opposed to a content refusal.
    pub fn transport_failure(&self) -> bool {
        self.status == Status::Blocked
            && self.reason.as_deref().is_some_and(|r| {
                !(r.starts_with("Refused")
                    || CONTENT_REASONS.contains(&r)
                    || FILE_REASONS.contains(&r))
            })
    }
}
pub const CONFLICT: &str = "ConflictingSource";
pub const BATCH_DUPLICATE: &str = "DuplicateSlugInBatch";
pub const UNRESOLVED: &str = "UnresolvedProject";
/// Another actor's record at this slug lacks its state: looked at again next scan.
pub const WAITING: &str = "AwaitingUnfinishedRecord";
const CONTENT_REASONS: [&str; 4] = [CONFLICT, BATCH_DUPLICATE, UNRESOLVED, WAITING];
const FILE_REASONS: [&str; 6] = [
    "TooLarge",
    "NotUtf8",
    "MissingFrontmatter",
    "MalformedFrontmatter",
    "MissingType",
    "UnknownType",
];

/// Who imports what: owner project, attribution and the provenance prefix
/// (the Claude project directory name) of every source path.
pub struct Plan<'a> {
    pub project: &'a str,
    pub actor: &'a str,
    pub source_prefix: &'a str,
}

pub enum Candidate {
    Ready { file: String, envelope: Envelope },
    Done(Entry),
}

fn safe_name(name: &str) -> String {
    if !crate::secret::contains(name) {
        name.into()
    } else {
        "<redacted-name>".into()
    }
}

/// Parse and validate every file locally. Secrets and malformed files are
/// refused here, before any network call.
pub fn prepare(caps: &Capabilities, plan: &Plan, files: &[(String, Vec<u8>)]) -> Vec<Candidate> {
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    let mut out = Vec::new();
    for (name, bytes) in files {
        let file = safe_name(name);
        let parsed = match memory_file::parse(name, bytes) {
            Ok(p) => p,
            Err(block) => {
                out.push(Candidate::Done(Entry::blocked(&file, format!("{block:?}"))));
                continue;
            }
        };
        let envelope = Envelope {
            version: 1,
            project: plan.project.into(),
            kind: parsed.kind.into(),
            slug: parsed.slug,
            content: parsed.content,
            source: Source {
                r#type: SOURCE_TYPE.into(),
                path: format!("{}:{name}", plan.source_prefix),
                hash: parsed.hash,
            },
            actor: plan.actor.into(),
            relations: vec![],
        };
        if let Some(hash) = seen.get(&envelope.slug) {
            let entry = Entry::of(&file, &envelope, Status::Duplicate);
            out.push(Candidate::Done(if *hash == envelope.source.hash {
                entry.with_reason("SameContentInBatch")
            } else {
                Entry {
                    status: Status::Blocked,
                    ..entry
                }
                .with_reason(BATCH_DUPLICATE)
            }));
            continue;
        }
        match validate(&envelope, caps) {
            Ok(_) => {
                // Only a candidate that can be written makes its slug seen; a
                // blocked first file must not turn a later identical one into a
                // duplicate even though nothing was saved.
                seen.insert(envelope.slug.clone(), envelope.source.hash.clone());
                out.push(Candidate::Ready { file, envelope });
            }
            Err(refusal) => {
                let mut entry = Entry::of(&file, &envelope, Status::Blocked);
                if refusal == Refusal::Secret {
                    entry.slug = None; // the slug comes from the name; keep nothing derived
                }
                out.push(Candidate::Done(
                    entry.with_reason(format!("Refused{refusal:?}")),
                ));
            }
        }
    }
    out
}

/// Offline accounting: what a real import would try to write.
pub fn offline(candidates: Vec<Candidate>) -> Vec<Entry> {
    candidates
        .into_iter()
        .map(|c| match c {
            Candidate::Ready { file, envelope } => Entry::of(&file, &envelope, Status::WouldWrite),
            Candidate::Done(entry) => entry,
        })
        .collect()
}

/// Why an import leaves the graph as one reading shows it.
enum Held {
    Duplicate,
    Conflicting,
    Waiting,
}

/// Same slug and hash is a duplicate. Another actor's fact at the slug is never
/// replaced: a saved one needs review, an unfinished one is its writer's to finish.
fn held(snapshot: &Snapshot, e: &Envelope) -> Option<Held> {
    let at_slug = || {
        snapshot.facts.iter().filter(|f| {
            !f.superseded && f.envelope.project == e.project && f.envelope.slug == e.slug
        })
    };
    if let Some(f) = at_slug().find(|f| !f.unfinished()) {
        if f.envelope.source.hash == e.source.hash && f.envelope.kind == e.kind {
            return Some(Held::Duplicate);
        }
        if f.envelope.actor != e.actor {
            return Some(Held::Conflicting);
        }
    }
    // A record without an actor is our own, and no writer will finish an old row
    // (version 0): nobody waits for either.
    let others = |actor: &str| !actor.is_empty() && actor != e.actor;
    at_slug()
        .any(|f| f.unfinished() && f.envelope.version != 0 && others(&f.envelope.actor))
        .then_some(Held::Waiting)
}

fn left(file: &str, e: &Envelope, held: Held) -> Entry {
    let blocked = |reason| Entry::of(file, e, Status::Blocked).with_reason(reason);
    match held {
        Held::Duplicate => Entry::of(file, e, Status::Duplicate),
        Held::Conflicting => blocked(CONFLICT),
        Held::Waiting => blocked(WAITING),
    }
}

/// What a file comes to without a write.
fn unwritten(file: &str, e: &Envelope, answer: Result<Choice<Held>, Error>) -> Entry {
    let entry = |status| Entry::of(file, e, status);
    match answer.and_then(|(copy, next)| Ok((copy, next?))) {
        Err(error) => entry(Status::Blocked).with_reason(format!("{error:?}")),
        Ok((_, Next::Held(why))) => left(file, e, why),
        Ok((_, Next::Saved(receipt))) => Entry {
            receipt: Some(receipt.0),
            ..entry(Status::Verified)
        },
        Ok((copy, Next::Write(history))) => Entry {
            supersedes: copy.is_some() || history.is_some(),
            ..entry(Status::WouldWrite)
        },
    }
}

/// Classify against the current facts and, unless `dry_run`, write through
/// `Memory::remember_unless`, which takes the same decision on the reading it
/// writes from. A changed fact from the same actor supersedes the current one.
pub fn apply<T: Transport>(
    m: &mut Memory<T>,
    caps: &Capabilities,
    plan: &Plan,
    candidates: Vec<Candidate>,
    dry_run: bool,
) -> Vec<Entry> {
    let current = m.reading(plan.project).map(|(snapshot, _)| snapshot);
    let current = current.map_err(|error| m.reason(&error));
    candidates
        .into_iter()
        .map(|c| {
            let (file, e) = match c {
                Candidate::Done(entry) => return entry,
                Candidate::Ready { file, envelope } => (file, envelope),
            };
            let snapshot = match &current {
                Ok(snapshot) => snapshot,
                Err(reason) => {
                    return Entry::of(&file, &e, Status::Blocked).with_reason(reason.clone())
                }
            };
            let answer = choose(snapshot, &e, held);
            // A dry run leaves out the write; a real run does so when there is none.
            if dry_run || matches!(answer, Ok((None, Ok(Next::Held(_))))) {
                return unwritten(&file, &e, answer);
            }
            match m.remember_unless(plan.project, &e, caps, held) {
                Ok(Ok((receipt, supersedes))) => Entry {
                    receipt: Some(receipt.0),
                    supersedes,
                    ..Entry::of(&file, &e, Status::Verified)
                },
                Ok(Err(why)) => left(&file, &e, why),
                Err(err) => Entry::of(&file, &e, Status::Blocked).with_reason(m.reason(&err)),
            }
        })
        .collect()
}

/// Import the given files of one memory directory; offline accounting when `m`
/// is None. A directory without a resolved project blocks every file.
pub fn import_dir<T: Transport>(
    m: Option<&mut Memory<T>>,
    caps: &Capabilities,
    dir: &crate::claude_dir::MemoryDir,
    actor: &str,
    files: &[(String, Vec<u8>)],
    dry_run: bool,
) -> Vec<Entry> {
    let Some(project) = dir.project.as_deref() else {
        return files
            .iter()
            .map(|(name, _)| Entry::blocked(&safe_name(name), UNRESOLVED))
            .collect();
    };
    let plan = Plan {
        project,
        actor,
        source_prefix: &dir.dir_name,
    };
    let candidates = prepare(caps, &plan, files);
    match m {
        None => offline(candidates),
        Some(m) => apply(m, caps, &plan, candidates, dry_run),
    }
}

#[cfg(test)]
#[path = "import_tests.rs"]
mod tests;
