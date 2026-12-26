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

trait Forge {
    fn find(&mut self, seq: i64) -> Result<Option<Pull>, String>;
    fn propose(&mut self, seq: i64, edit: &Revision) -> Result<Proposal, String>;
    fn close(&mut self, pull: &Pull) -> Result<(), String>;
}

/// Reconcile one publication. The caller holds the same release lock as the scheduled publisher.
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

/// Read the wish chain, then reconcile proposals under the caller's remaining budget.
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
    let git = github::Github { repo, token };
    let statuses = crate::ci_watch::github::bounded(
        deadline.saturating_duration_since(Instant::now()),
        || reconcile(&wishes, heads.rows, &mut retired, git),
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
    mut forge: impl Forge,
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
                    if let Some(pull) = forge
                        .find(old.seq)?
                        .filter(|pull| pull.state == PullState::Open)
                    {
                        forge.close(&pull)?;
                    }
                    retired.insert(old.seq);
                }
            }
            let edit = head.body.value.map(|value| Revision {
                key: key.clone(),
                before: head.body.before,
                value,
            });
            if let Some(edit) = edit {
                if let Err(reason) =
                    policy::target(&key).and_then(|target| target.validate(edit.value))
                {
                    return Ok(json!({"state": "refused", "reason": reason}));
                }
                return placing(&mut forge, head.seq, &edit);
            }
            let previous = wishes
                .get(&head.body.replaces)
                .and_then(|row| {
                    Some(Revision {
                        key: key.clone(),
                        before: row.body.before,
                        value: row.body.value?,
                    })
                })
                .ok_or("the request being undone could not be read")?;
            withdraw(&mut forge, head.seq, head.body.replaces, &previous)
        })();
        let mut status =
            result.unwrap_or_else(|reason| json!({"state": "unknown", "reason": reason}));
        status["seq"] = json!(head.seq);
        statuses.insert(key, status);
    }
    statuses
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

/// Close an unmerged proposal, or request its inverse after merge.
fn withdraw(
    forge: &mut impl Forge,
    seq: i64,
    previous: i64,
    edit: &Revision,
) -> Result<Value, String> {
    match forge.find(previous)? {
        Some(pull) if pull.state == PullState::Merged => placing(
            forge,
            seq,
            &Revision {
                key: edit.key.clone(),
                before: edit.value,
                value: edit.before,
            },
        ),
        Some(pull) if pull.state == PullState::Open => {
            forge.close(&pull)?;
            Ok(json!({"state": "undone"}))
        }
        _ => Ok(json!({"state": "undone"})),
    }
}

#[cfg(test)]
mod tests;
