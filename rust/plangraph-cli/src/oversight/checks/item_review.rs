//! An item in review has a review run, or it goes back to open.
//!
//! The check reads the state itself, so it covers every way into `in_review`. For a lane with a
//! known head and a tier that needs a review it starts `plangraph review` once per head. An item
//! that stays 30 minutes without a running or finished review goes back to open with the reason.

use super::{operational::sources, Context, Observation};
use crate::feeder::{SlowKeeper, Transport};
use crate::oversight::finding::{Severity, Signal};
use crate::watchers::passthrough_names;
#[cfg(target_os = "linux")]
use pg_worker_core::priority::Class;
use pg_worker_core::{
    ci_docs_only::is_full_sha as full_sha,
    run::record::{releases_ownership, valid_item_key},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub(in crate::oversight) const ID: &str = "item.review";
const STALE: i64 = 1_800;
/// Bounds of one pass, so a backlog neither floods the review hosts nor exceeds the check time.
const STARTS: usize = 6;
const RETURNS: usize = 10;
const BUDGET: Duration = Duration::from_secs(20);
const SNAPSHOT: &str = "snapshot?fmt=json&open=1&blocks=items&fields=state,kind,review_tier,epoch,evidence,reviews,reviewer_run";
const CONFIG: &str = ".local/share/plangraph/keeper.json";

/// What the check remembers about one item between passes.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Seen {
    epoch: i64,
    head: String,
    /// When the item last had a review, or was first seen without one.
    since: i64,
    started: bool,
}

/// The registered checkout of one project.
struct Repo {
    path: String,
    reference: String,
}

/// The newest commit of the item's current epoch.
fn head(item: &Value) -> Option<&str> {
    item["evidence"]
        .as_array()?
        .iter()
        .rev()
        .filter(|row| row["epoch"] == item["epoch"])
        .filter(|row| matches!(row["kind"].as_str(), Some("commit" | "commit+ci")))
        .find_map(|row| row["ref"]["commit"].as_str().filter(|sha| full_sha(sha)))
}

/// Whether a run record is a review of this head for this item, running or finished.
fn reviews(run: &Value, key: &str, head: &str) -> bool {
    let named: Vec<&str> = run["item_keys"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(std::iter::once(&run["item_key"]))
        .filter_map(Value::as_str)
        .collect();
    let status = run["status"].as_str().unwrap_or_default();
    run["role"] == "review"
        && run["head_sha"] == head
        && (named.is_empty() || named.contains(&key))
        && (status == "completed" || !releases_ownership(status))
}

/// The repository map of the Keeper's own configuration.
fn repos(ctx: &Context<'_>) -> Result<BTreeMap<String, Repo>, String> {
    let bytes = ctx
        .probe
        .read_file(&ctx.home.join(CONFIG))?
        .ok_or("the Keeper configuration is absent")?;
    let config: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "the Keeper configuration is not JSON".to_owned())?;
    let repos = config["repos"]
        .as_object()
        .ok_or("the Keeper configuration has no repos")?;
    Ok(repos
        .iter()
        .filter_map(|(project, entry)| {
            let path = entry.as_str().or_else(|| entry["path"].as_str())?;
            let reference = entry["ref"].as_str().unwrap_or("main");
            Some((
                project.clone(),
                Repo {
                    path: path.to_owned(),
                    reference: reference.to_owned(),
                },
            ))
        })
        .collect())
}

/// Start one review in its own user unit, which outlives this short-lived check.
fn start(ctx: &Context<'_>, repo: &Repo, key: &str, head: &str) -> Result<(), String> {
    let git = |args: &[&str]| -> Result<String, String> {
        let output = ctx
            .probe
            .run("git", &[&["-C", repo.path.as_str()], args].concat())?;
        let text = output.stdout.trim().to_owned();
        if output.code == Some(0) && full_sha(&text) {
            Ok(text)
        } else {
            Err("the head is not in the registered repository".into())
        }
    };
    let mut base = git(&["merge-base", &repo.reference, head])?;
    // A head that already landed has no range against the target; review its own change.
    if base == head {
        base = git(&["rev-parse", "--verify", &format!("{head}^1")])?;
    }
    let binary = std::env::current_exe().map_err(|error| error.to_string())?;
    let digest = format!("{:x}", Sha256::digest(format!("{key}\n{head}")));
    let mut args: Vec<String> = ["--user", "--collect", "--quiet", "--service-type=exec"]
        .map(str::to_owned)
        .into();
    #[cfg(target_os = "linux")]
    args.extend(pg_worker_core::priority::unit_properties(Class::AGENT));
    args.push(format!("--unit=plangraph-item-review-{}", &digest[..16]));
    args.push(format!("--working-directory={}", repo.path));
    // `-E NAME` takes each value from systemd-run's own environment, not from the command line.
    for name in passthrough_names(std::env::vars_os().map(|(name, _)| name)) {
        args.extend(["-E".to_owned(), name]);
    }
    args.push("--".to_owned());
    args.push(binary.display().to_string());
    args.extend(
        [
            "review", "--repo", &repo.path, "--head", head, "--base", &base, "--item", key,
        ]
        .map(str::to_owned),
    );
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match ctx.probe.run("systemd-run", &args)?.code {
        Some(0) => Ok(()),
        _ => Err("the review unit could not start".into()),
    }
}

/// One pass over the items in review.
fn observe(ctx: &Context<'_>, keeper: &dyn Transport) -> Result<Observation, String> {
    let began = Instant::now();
    let snapshot = keeper.call(SNAPSHOT, None)?;
    let items = snapshot["items"]
        .as_array()
        .ok_or("keeper snapshot missing items")?;
    let (runs, unread) = sources::runs(ctx)?;
    let repos = repos(ctx)?;
    let prior: BTreeMap<String, Seen> = if ctx.prior.is_null() {
        BTreeMap::new()
    } else {
        serde_json::from_value(ctx.prior.clone()).map_err(|_| "invalid review checkpoint")?
    };
    let mut ledger = BTreeMap::new();
    let (mut signals, mut failures) = (Vec::new(), Vec::new());
    let (mut starts, mut returns) = (0, 0);
    for item in items {
        // Only a lane is reviewed by an agent; questions and operator tasks wait for people.
        if item["state"] != "in_review" || item["kind"].as_str().is_some_and(|k| k != "lane") {
            continue;
        }
        let (Some(key), Some(epoch)) = (item["key"].as_str(), item["epoch"].as_i64()) else {
            continue;
        };
        if !valid_item_key(key) {
            continue;
        }
        let head = head(item);
        let mut seen = prior
            .get(key)
            .filter(|seen| seen.epoch == epoch && Some(seen.head.as_str()) == head)
            .cloned()
            .unwrap_or_else(|| Seen {
                epoch,
                head: head.unwrap_or_default().to_owned(),
                since: ctx.now,
                started: false,
            });
        let tier_none = item["review_tier"] == "none";
        let reviewed = item["reviews"].as_array().is_some_and(|v| !v.is_empty())
            || item["reviewer_run"].as_str().is_some_and(|v| !v.is_empty())
            || head.is_some_and(|head| runs.iter().any(|run| reviews(run, key, head)));
        let mut blocked = None;
        if reviewed {
            seen.since = ctx.now;
        } else if let Some(head) = head.filter(|_| !tier_none && !seen.started) {
            let project = key.split_once(':').map_or("", |(project, _)| project);
            match repos.get(project) {
                _ if unread.is_some() => {}
                None => blocked = Some(format!("no repository is registered for {project}")),
                // A full pass leaves the item waiting for its start, without ageing it.
                Some(_) if starts == STARTS || began.elapsed() > BUDGET => seen.since = ctx.now,
                Some(repo) => match start(ctx, repo, key, head) {
                    Ok(()) => {
                        starts += 1;
                        seen.started = true;
                        seen.since = ctx.now;
                    }
                    Err(error) => blocked = Some(error),
                },
            }
        }
        let stale = ctx.now.saturating_sub(seen.since) >= STALE;
        let reason = match head {
            _ if reviewed => None,
            None => Some("it has no commit evidence to review".to_owned()),
            Some(_) if !stale => None,
            Some(_) if tier_none => Some(
                "review tier is none and its commit evidence did not close it in 30 minutes"
                    .to_owned(),
            ),
            Some(head) => Some(match blocked {
                Some(why) => format!("no review of {} could start: {why}", &head[..12]),
                None => format!("no review of {} ran within 30 minutes", &head[..12]),
            }),
        };
        // Unreadable run records cannot show that no review runs.
        if let Some(reason) = reason.filter(|_| unread.is_none()) {
            if returns < RETURNS && began.elapsed() <= BUDGET {
                returns += 1;
                let body = json!({"key":key,"epoch":epoch,"reason":reason});
                match keeper.call("review_return?fmt=json", Some(body)) {
                    Ok(_) => {
                        let mut signal = Signal::new(
                            &format!("{key}@{epoch}"),
                            Severity::Warn,
                            &format!("{key} went from review back to open: {reason}"),
                        );
                        signal.evidence = json!({"key":key,"epoch":epoch,"reason":reason});
                        signals.push(signal);
                        continue;
                    }
                    Err(error) => failures.push(format!("{key}: {error}")),
                }
            }
        }
        ledger.insert(key.to_owned(), seen);
    }
    let blind = unread.into_iter().chain(failures.into_iter().take(3));
    let blind = blind.collect::<Vec<_>>().join(" | ");
    Ok(Observation {
        signals,
        data: json!(ledger),
        complete: blind.is_empty(),
        blind: (!blind.is_empty()).then_some(blind),
    })
}

/// Run one pass against the configured Keeper.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    observe(
        ctx,
        &SlowKeeper {
            env: ctx.env,
            max_time_secs: 8,
        },
    )
}

#[cfg(test)]
#[path = "item_review_tests.rs"]
mod tests;
