//! Lane branches ahead of main whose commit and item have both gone quiet.
use super::{items::Latest, signal};
use crate::oversight::finding::Signal;
use crate::oversight::probe::Probe;
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, Instant};

const PREFIX: &str = "refs/remotes/origin/lane/";
const IDLE_LANE: i64 = 24 * 3600;
/// No git command starts after this much of the scan.
const BUDGET: Duration = Duration::from_secs(8);

/// A lane ref with commits of its own and no commit for a day.
pub(super) struct Lane {
    name: String,
    commits: u64,
}

/// Run one read-only git command in the oversight checkout.
fn git(probe: &dyn Probe, repo: &Path, args: &[&str]) -> Result<String, String> {
    let repo = repo.to_string_lossy();
    let mut command = vec!["-C", repo.as_ref()];
    command.extend(args);
    let output = probe.run("git", &command)?;
    if output.code != Some(0) {
        return Err(format!("git {} did not succeed", args[0]));
    }
    Ok(output.stdout)
}

/// List the quiet lanes from the local remote-tracking refs, without fetching. A lane that
/// cannot be counted is named beside the others, which are still reported.
pub(super) fn ahead(
    probe: &dyn Probe,
    repo: &Path,
    now: i64,
) -> Result<(Vec<Lane>, Option<String>), String> {
    let started = Instant::now();
    let format = "--format=%(refname) %(committerdate:unix)";
    let listing = git(probe, repo, &["for-each-ref", format, PREFIX])?;
    let mut lanes = Vec::new();
    let mut skipped = None;
    for line in listing.lines() {
        let Some((reference, stamp)) = line.split_once(' ') else {
            continue;
        };
        let Some(name) = reference.strip_prefix(PREFIX) else {
            continue;
        };
        let quiet = stamp
            .parse::<i64>()
            .is_ok_and(|at| now.saturating_sub(at) > IDLE_LANE);
        if !quiet {
            continue;
        }
        if started.elapsed() > BUDGET {
            skipped = Some("lane scan ran out of time".into());
            break;
        }
        let range = format!("origin/main..origin/lane/{name}");
        let count = git(probe, repo, &["rev-list", "--count", &range]).and_then(|count| {
            count
                .trim()
                .parse::<u64>()
                .map_err(|_| "invalid commit count".into())
        });
        match count {
            Ok(0) => {}
            Ok(commits) => lanes.push(Lane {
                name: name.into(),
                commits,
            }),
            Err(error) => skipped = Some(format!("{name}: {error}")),
        }
    }
    Ok((lanes, skipped))
}

/// Lower case with every other run of characters as one dash, as lane names are formed.
fn slug(text: &str) -> String {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// Report quiet lanes whose item has no event within the same day.
pub(super) fn signals(lanes: &[Lane], items: &[Value], latest: &Latest, now: i64) -> Vec<Signal> {
    lanes
        .iter()
        .filter_map(|lane| {
            let item = items.iter().find(|item| {
                item["key"]
                    .as_str()
                    .is_some_and(|key| slug(key) == slug(&lane.name))
            });
            let key = item.and_then(|item| item["key"].as_str());
            let busy = key.is_some_and(|key| {
                latest
                    .get(key)
                    .is_some_and(|at| now.saturating_sub(*at) <= IDLE_LANE)
            });
            (!busy).then(|| {
                let identity = key.map_or_else(|| format!("lane:{}", lane.name), str::to_owned);
                let text = format!(
                    "lane {} is {} commit(s) ahead of main and idle for a day",
                    lane.name, lane.commits
                );
                signal("lane_idle", &identity, &text)
            })
        })
        .collect()
}
