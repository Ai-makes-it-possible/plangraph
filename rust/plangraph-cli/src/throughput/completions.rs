//! Independent merge and deployment milestones over verified landing membership.
use super::{
    database::{database_error, query, table_exists},
    read_input, timestamp, Hour, HOUR,
};
use pg_worker_core::lane_delete::valid_sha;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::Path,
};

pub(super) struct Release {
    item: String,
    epoch: i64,
    landed_sha: String,
    observed_at: i64,
}

/// Project current-epoch verified host release receipts from the published Keeper snapshot.
pub(super) fn releases(snapshot: &Value, project: &str, window: Range<i64>) -> Vec<Release> {
    let mut releases = Vec::new();
    for item in snapshot["items"].as_array().into_iter().flatten() {
        let Some((key, epoch)) = item["key"].as_str().zip(item["epoch"].as_i64()) else {
            continue;
        };
        if item["project"] != project || !key.starts_with(&format!("{project}:")) || epoch < 0 {
            continue;
        }
        for receipt in item["evidence"].as_array().into_iter().flatten() {
            if receipt["kind"] != "deploy"
                || receipt["verified"] != true
                || receipt["epoch"] != epoch
            {
                continue;
            }
            let Some(at) = receipt["at"]
                .as_str()
                .and_then(|stamp| timestamp(stamp).ok())
                .filter(|at| window.contains(at))
            else {
                continue;
            };
            let proof = &receipt["ref"];
            let Some(heads) = proof["landings"].as_array() else {
                continue;
            };
            if proof["source"] != "host-sync"
                || heads.is_empty()
                || !heads
                    .iter()
                    .all(|head| head.as_str().is_some_and(valid_sha))
                || !proof["hosts"].as_object().is_some_and(|hosts| {
                    !hosts.is_empty()
                        && hosts
                            .values()
                            .all(|head| head.as_str().is_some_and(valid_sha))
                })
            {
                continue;
            }
            releases.extend(heads.iter().filter_map(Value::as_str).map(|head| Release {
                item: key.into(),
                epoch,
                landed_sha: head.into(),
                observed_at: at,
            }));
        }
    }
    releases
}

/// Save independently observed releases. Membership may become available in a later import.
pub(super) fn store(db: &Connection, repo: &str, releases: &[Release]) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS throughput_live_receipt(
            repo TEXT NOT NULL, item TEXT NOT NULL, epoch INTEGER NOT NULL, landed_sha TEXT NOT NULL,
            observed_at INTEGER NOT NULL, PRIMARY KEY(repo,item,epoch,landed_sha,observed_at)
        );",
    )?;
    super::repository_move::index_keys(db, "throughput_live_receipt")?;
    let mut insert =
        db.prepare("INSERT OR IGNORE INTO throughput_live_receipt VALUES(?1,?2,?3,?4,?5)")?;
    for row in releases {
        insert.execute(params![
            repo,
            row.item,
            row.epoch,
            row.landed_sha,
            row.observed_at
        ])?;
    }
    Ok(())
}

#[derive(Default)]
struct Counts {
    verified_batches: u64,
    added_batches: u64,
    merged: u64,
    live: u64,
    unattributed: u64,
}

impl Counts {
    /// Preserve the legacy total while also exposing the verified count.
    fn attach(&self, row: &mut Value) {
        row["verified_batches_merged"] = json!(self.verified_batches);
        row["batches_merged"] =
            json!(row["batches_merged"].as_u64().unwrap_or_default() + self.added_batches);
        row["items_merged"] = json!((self.unattributed == 0).then_some(self.merged));
        row["items_live"] = json!((self.unattributed == 0).then_some(self.live));
        row["items_merged_observed"] = json!(self.merged);
        row["items_live_observed"] = json!(self.live);
        row["unknown_item_landings"] = json!(self.unattributed);
    }

    /// Add one covered hour to the UTC day.
    fn add(&mut self, hour: &Self) {
        self.verified_batches += hour.verified_batches;
        self.added_batches += hour.added_batches;
        self.merged += hour.merged;
        self.live += hour.live;
        self.unattributed += hour.unattributed;
    }
}

#[derive(Default)]
struct Milestones<'a> {
    batches: BTreeMap<u64, (&'a str, i64)>,
    merged: BTreeMap<&'a str, Vec<(&'a str, i64)>>,
    unattributed: BTreeMap<&'a str, i64>,
}

impl<'a> Milestones<'a> {
    /// Read oldest-first membership and withhold conflicting receipts from counts.
    fn from_membership(membership: &'a [Value], gaps: &[Value]) -> Result<Self, String> {
        let conflicts: BTreeSet<_> = gaps
            .iter()
            .filter(|gap| {
                gap["reason"] == "membership_conflict" || gap["reason"] == "membership_unknown"
            })
            .filter_map(|gap| gap["landed_sha"].as_str())
            .collect();
        let mut milestones = Self::default();
        for row in membership {
            let sha = row["landed_sha"]
                .as_str()
                .ok_or("membership missing landing SHA")?;
            if conflicts.contains(sha) {
                continue;
            }
            let at = row["landed_at"]
                .as_i64()
                .ok_or("membership missing landing time")?;
            for part in row["parts"].as_array().into_iter().flatten() {
                let pr = part["pr"].as_u64().ok_or("membership missing PR number")?;
                milestones.batches.entry(pr).or_insert((sha, at));
                let Some(items) = part["items"].as_array() else {
                    milestones.unattributed.insert(sha, at);
                    continue;
                };
                for item in items.iter().filter_map(Value::as_str) {
                    milestones.merged.entry(item).or_default().push((sha, at));
                }
            }
        }
        Ok(milestones)
    }

    /// Count the first release that covers the latest proved delivery at its observation time.
    fn live(&self, db: &Connection, repo: &str) -> Result<Vec<Value>, String> {
        if !table_exists(db, "throughput_live_receipt").map_err(database_error)? {
            return Ok(Vec::new());
        }
        let rows = query(
            db,
            "SELECT item,landed_sha,observed_at,epoch
            FROM throughput_live_receipt WHERE repo COLLATE NOCASE=?1 ORDER BY observed_at,item,landed_sha,epoch",
            repo,
        )?;
        let mut seen = BTreeSet::new();
        Ok(rows
            .into_iter()
            .filter(|row| {
                let Some((key, at)) = row["item"].as_str().zip(row["observed_at"].as_i64()) else {
                    return false;
                };
                self.merged
                    .get(key)
                    .and_then(|landings| landings.iter().rev().find(|(_, merged)| *merged <= at))
                    .is_some_and(|(sha, _)| row["landed_sha"] == *sha)
                    && seen.insert(key.to_owned())
            })
            .collect())
    }
}

/// Aggregate only within the captured half-open hours, including partial days.
pub(super) fn roll_up(
    db: &Connection,
    repo: &str,
    (membership, gaps): (&[Value], &[Value]),
    hours: &mut [Value],
    days: &mut [Value],
) -> Result<(Vec<Value>, Vec<Value>), String> {
    let milestones = Milestones::from_membership(membership, gaps)?;
    let live = milestones.live(db, repo)?;
    let covered: BTreeSet<_> = live.iter().filter_map(|row| row["item"].as_str()).collect();
    let live_gaps = milestones
        .merged
        .iter()
        .filter(|(item, _)| !covered.contains(*item))
        .map(|(item, landings)| {
            json!({"item":item,"landed_sha":landings[0].0,"reason":"live_receipt_unobserved"})
        })
        .chain(milestones.unattributed.keys().map(|sha| {
            json!({"item":null,"landed_sha":sha,"reason":"landing_items_unobserved"})
        }))
        .collect();
    let summaries = query(
        db,
        "SELECT landed_sha FROM landing WHERE repo COLLATE NOCASE=?1
        AND json_array_length(parts)>0 AND unixepoch(landed_at) IS NOT NULL",
        repo,
    )?;
    let legacy: BTreeSet<_> = summaries
        .iter()
        .filter_map(|row| row["landed_sha"].as_str())
        .collect();
    let mut counts = BTreeMap::<i64, Vec<(i64, Counts)>>::new();
    let mut add = |at: i64, event| {
        counts
            .entry(at.div_euclid(HOUR) * HOUR)
            .or_default()
            .push((at, event));
    };
    for (sha, at) in milestones.batches.values() {
        add(
            *at,
            Counts {
                verified_batches: 1,
                added_batches: u64::from(!legacy.contains(sha)),
                ..Counts::default()
            },
        );
    }
    for entries in milestones.merged.values() {
        add(
            entries[0].1,
            Counts {
                merged: 1,
                ..Counts::default()
            },
        );
    }
    for at in milestones.unattributed.values() {
        add(
            *at,
            Counts {
                unattributed: 1,
                ..Counts::default()
            },
        );
    }
    for row in &live {
        if let Some(at) = row["observed_at"].as_i64() {
            add(
                at,
                Counts {
                    live: 1,
                    ..Counts::default()
                },
            );
        }
    }

    let mut by_day = BTreeMap::<String, Counts>::new();
    for hour in hours {
        let date = hour["hour"].as_str().ok_or("missing throughput hour")?;
        let bucket = timestamp(date)?;
        let cutoff = bucket
            + hour["observed_seconds"]
                .as_i64()
                .ok_or("missing hourly coverage")?;
        let mut total = Counts::default();
        for (at, count) in counts.get(&bucket).into_iter().flatten() {
            if *at < cutoff {
                total.add(count);
            }
        }
        by_day.entry(date[..10].to_owned()).or_default().add(&total);
        total.attach(hour);
    }
    let empty = Counts::default();
    for day in days {
        let date = day["day"].as_str().ok_or("missing throughput day")?;
        let total = by_day.get(date).unwrap_or(&empty);
        total.attach(day);
    }
    Ok((live, live_gaps))
}
/// Count closure timestamps and retain the same snapshot for independent live evidence.
pub(super) fn snapshot(
    path: &Path,
    project: &str,
    start: i64,
    end: i64,
    hours: &mut BTreeMap<i64, Hour>,
) -> Result<Value, String> {
    let data: Value = read_input(path)?;
    if let Some(generated) = data["generated"].as_str() {
        if timestamp(generated)? < end {
            return Err("keeper snapshot predates the requested cutoff".into());
        }
    }
    let items = data["items"]
        .as_array()
        .ok_or("keeper snapshot has no items array")?;
    let mut seen = std::collections::HashSet::new();
    for item in items
        .iter()
        .filter(|v| v["project"] == project && v["state"] == "done")
    {
        let Some(done) = item["done_at"].as_str() else {
            continue;
        };
        let at = timestamp(done)?;
        if (start..end).contains(&at) {
            let key = item["key"].as_str().ok_or("keeper item has no key")?;
            if seen.insert(key) {
                // Between an earlier unfilled hour and this window nothing is asked for.
                if let Some(hour) = hours.get_mut(&(at.div_euclid(HOUR) * HOUR)) {
                    hour.items_closed += 1;
                }
            }
        }
    }
    Ok(data)
}
