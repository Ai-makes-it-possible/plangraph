//! Convert the owner's kept wishes to forge proposals and report their state to the page.
mod github;

use super::{policy, Wish};
use crate::fleet_msg::Failure;
use crate::owner_web::{
    keeper,
    store::{follow, Row},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant},
};

pub(crate) const ENABLED: &str = "PLANGRAPH_WEB_SETTINGS_WRITE";
const LIMIT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, PartialEq, Eq)]
enum PullState {
    Open,
    Closed,
    Merged,
}

#[derive(Clone)]
struct Pull {
    number: u64,
    link: String,
    state: PullState,
}

struct Revision {
    key: String,
    before: u64,
    value: u64,
}

enum Proposal {
    Opened(Pull),
    AlreadyThere,
    Refused(String),
}

enum BranchCleanup {
    Gone,
    Kept,
}

trait Forge {
    fn find(&mut self, seq: i64) -> Result<Option<Pull>, String>;
    fn propose(&mut self, seq: i64, edit: &Revision) -> Result<Proposal, String>;
    fn close(&mut self, pull: &Pull) -> Result<(), String>;
    /// Finish cleanup by deleting a verified event branch or leaving a foreign branch in place.
    fn discard(&mut self, seq: i64, edit: &Revision) -> Result<BranchCleanup, String>;
    fn configured(&mut self, key: &str) -> Result<Option<u64>, String>;
}

/// Reconcile one publication under the shared settings ledger lock.
pub(crate) fn run(
    repo: &str,
    env: &BTreeMap<String, String>,
    token: Option<&str>,
    ledger: &Path,
) -> Result<Value, Failure> {
    let started_at = super::now();
    let start = Instant::now();
    let result = reconcile_kept(repo, env, token, ledger, start + LIMIT);
    let (outcome, details) = match &result {
        Ok(statuses) => ("read", json!({"settings": statuses})),
        Err(Failure::Refused(reason) | Failure::Transport(reason)) => {
            ("unknown", json!({"reason": reason}))
        }
    };
    eprintln!(
        "settings publisher: {}",
        json!({"started_at": started_at, "finished_at": super::now(),
            "duration_ms": start.elapsed().as_millis(), "outcome": outcome, "details": details})
    );
    result
}

/// Read the wish chain and reconcile proposals within this publication's deadline.
fn reconcile_kept(
    repo: &str,
    env: &BTreeMap<String, String>,
    token: Option<&str>,
    ledger: &Path,
    deadline: Instant,
) -> Result<Value, Failure> {
    let _lock = crate::atomic::lock_for(ledger, Duration::from_secs(2)).map_err(|_| {
        Failure::Transport("another settings publication still holds the lock".into())
    })?;
    let keeper = keeper(env)?;
    let token =
        token.ok_or_else(|| Failure::Refused("settings publisher has no forge login".into()))?;
    let mut wishes = BTreeMap::new();
    let heads = follow::<Wish>(&keeper, None, Some(deadline), |row| {
        wishes.insert(row.seq, row.clone());
    })?;
    let mut retired: BTreeSet<i64> = std::fs::read(ledger)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut git = github::Github {
        repo,
        request: &|args| crate::ci_watch::github::authenticated_api(token, args),
    };
    let statuses = crate::ci_watch::github::bounded(
        deadline.saturating_duration_since(Instant::now()),
        || reconcile(&wishes, heads.rows, &mut retired, &mut git),
    );
    if let Err(error) = crate::atomic::write(ledger, json!(retired).to_string().as_bytes()) {
        eprintln!(
            "settings publisher: could not save retired proposals ({})",
            error.kind()
        );
    }
    Ok(json!(statuses))
}

/// Close an older open proposal before opening one for the latest wish for the same key.
fn reconcile(
    wishes: &BTreeMap<i64, Row<Wish>>,
    heads: BTreeMap<String, Row<Wish>>,
    retired: &mut BTreeSet<i64>,
    forge: &mut impl Forge,
) -> BTreeMap<String, Value> {
    let mut statuses = BTreeMap::new();
    for (key, head) in heads {
        let superseded = wishes.values().filter(|wish| {
            wish.key == key
                && wish.seq < head.seq
                && (head.body.value.is_some() || wish.seq != head.body.replaces)
        });
        let result = (|| {
            for old in superseded {
                if !retired.contains(&old.seq) {
                    let pull = forge.find(old.seq)?;
                    if pull
                        .as_ref()
                        .is_none_or(|pull| pull.state != PullState::Merged)
                    {
                        if let Some(edit) = proposal_revision(old, wishes) {
                            abandon(forge, old.seq, &edit, pull.as_ref())?;
                        }
                    }
                    retired.insert(old.seq);
                }
            }
            if let Some(edit) = revision(&head) {
                if let Err(reason) =
                    policy::target(&key).and_then(|target| target.validate(edit.value))
                {
                    return Ok(json!({"state": "refused", "reason": reason}));
                }
                return placing(forge, head.seq, &edit);
            }
            let previous = replaced_revision(&head, wishes)
                .ok_or("the request being undone could not be read")?;
            withdraw(forge, head.seq, head.body.replaces, &previous, retired)
        })();
        let mut status =
            result.unwrap_or_else(|reason| json!({"state": "unknown", "reason": reason}));
        status["seq"] = json!(head.seq);
        statuses.insert(key, status);
    }
    statuses
}

/// Recover the source change requested by a save.
fn revision(row: &Row<Wish>) -> Option<Revision> {
    Some(Revision {
        key: row.key.clone(),
        before: row.body.before,
        value: row.body.value?,
    })
}

/// Find the original save of this undo in the same setting's chain.
fn replaced_revision(row: &Row<Wish>, wishes: &BTreeMap<i64, Row<Wish>>) -> Option<Revision> {
    wishes
        .get(&row.body.replaces)
        .filter(|previous| previous.key == row.key)
        .and_then(revision)
}

/// Recover the change associated with an event branch.
fn proposal_revision(row: &Row<Wish>, wishes: &BTreeMap<i64, Row<Wish>>) -> Option<Revision> {
    revision(row).or_else(|| replaced_revision(row, wishes).map(|edit| edit.inverse()))
}

impl Revision {
    /// Change the requested value back to its source value.
    fn inverse(&self) -> Self {
        Self {
            key: self.key.clone(),
            before: self.value,
            value: self.before,
        }
    }
}

/// Close an open proposal before checking whether its branch can be removed.
fn abandon(
    forge: &mut impl Forge,
    seq: i64,
    edit: &Revision,
    pull: Option<&Pull>,
) -> Result<BranchCleanup, String> {
    if let Some(pull) = pull.filter(|pull| pull.state == PullState::Open) {
        forge.close(pull)?;
    }
    forge.discard(seq, edit)
}

/// Find the proposal for this event before attempting to create it.
fn placing(forge: &mut impl Forge, seq: i64, edit: &Revision) -> Result<Value, String> {
    let proposal = match forge.find(seq)? {
        Some(pull) => Proposal::Opened(pull),
        None => forge.propose(seq, edit)?,
    };
    Ok(match proposal {
        Proposal::Opened(pull) if pull.state == PullState::Closed => {
            json!({"state": "refused", "reason": "the pull request was closed", "link": pull.link})
        }
        Proposal::Opened(pull) => {
            json!({"state": "waiting", "link": pull.link, "target": edit.value})
        }
        Proposal::AlreadyThere => json!({"state": "saved", "target": edit.value}),
        Proposal::Refused(reason) => json!({"state": "refused", "reason": reason}),
    })
}

/// Close an unmerged proposal and retire retained branches, or request its inverse after merge.
fn withdraw(
    forge: &mut impl Forge,
    seq: i64,
    previous: i64,
    edit: &Revision,
    retired: &mut BTreeSet<i64>,
) -> Result<Value, String> {
    if retired.contains(&previous) {
        return Ok(json!({"state": "undone"}));
    }
    let pull = forge.find(previous)?;
    if pull
        .as_ref()
        .is_some_and(|pull| pull.state == PullState::Merged)
    {
        return placing(forge, seq, &edit.inverse());
    }
    if matches!(
        abandon(forge, previous, edit, pull.as_ref())?,
        BranchCleanup::Kept
    ) {
        retired.insert(previous);
    } else if pull.is_none() && forge.configured(&edit.key)? == Some(edit.value) {
        return Ok(json!({"state": "refused",
            "reason": "main already has the requested value and no proposal recorded this change"}));
    }
    Ok(json!({"state": "undone"}))
}

#[cfg(test)]
mod tests;
