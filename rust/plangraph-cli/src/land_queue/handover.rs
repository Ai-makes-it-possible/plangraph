//! Local batch handovers and their exact forge readback.
use super::{pace, state::Receipts, votes, Ctx};
use crate::ci_watch::github::{same_repository, Github};
use chrono::{DateTime, Utc};
use pg_worker_core::{
    lane_delete::valid_sha,
    run::{
        chain_record::{self, Landing, LandingQueue, Receipt, Step, Vote},
        record, record_file, review_signal,
    },
};
use serde_json::Value;
use std::{fs, path::Path};

pub(super) const REFUSAL: &str = "handover";
const READBACK: &str = "merge-readback";

pub(super) struct Claim {
    pub run: String,
    pub number: Option<u64>,
    writer_head: Option<String>,
    handed_head: Option<String>,
}

impl Claim {
    pub(super) fn read(state: &Path, run: &str, writer: &Value) -> Option<Self> {
        let dir = record::run_dir(state, run).ok()?;
        let chain = dir.join("chain");
        let declared = writer["batch_steps_file"].is_string();
        if !declared
            && ![Landing::FILE, Vote::FILE]
                .iter()
                .any(|file| chain.join(file).symlink_metadata().is_ok())
        {
            return None;
        }
        let landing = chain_record::read::<Landing>(state, run);
        let landing = landing.ok().flatten();
        let writer_head = writer["final_head"]
            .as_str()
            .or_else(|| writer["head_sha"].as_str())
            .map(str::to_owned)
            .or_else(|| {
                chain_record::read::<Vote>(state, run)
                    .ok()
                    .flatten()
                    .map(|row| row.detail.head)
            });
        Some(Self {
            run: run.into(),
            number: landing.as_ref().map(|row| row.detail.number),
            handed_head: landing.map(|row| row.detail.reviewed_head),
            writer_head,
        })
    }

    pub(super) fn matches(&self, number: u64, head: &str) -> bool {
        self.number == Some(number)
            || self.writer_head.as_deref() == Some(head)
            || self.handed_head.as_deref() == Some(head)
    }
}

#[derive(PartialEq)]
pub(super) struct Named {
    landing: Receipt<Landing>,
    vote: Receipt<Vote>,
    pub reviews: Vec<votes::Review>,
    prior: Option<Receipt<LandingQueue>>,
}

fn same_binding<A, B>(left: &Receipt<A>, right: &Receipt<B>) -> bool {
    left.common.writer_run_id == right.common.writer_run_id
        && left.common.repository == right.common.repository
        && left.common.batch_id == right.common.batch_id
        && left.common.items == right.common.items
}

impl Named {
    fn read(ctx: &Ctx<'_>, run: &str, number: u64, head: &str) -> Option<Self> {
        let state = super::state::run_state(ctx.home);
        let dir = record::run_dir(&state, run).ok()?;
        let writer = local_record(&dir, run)?;
        if writer["role"] != "implement" || writer["final_head"] != head {
            return None;
        }
        let owned = chain_record::owned(&state, run, false);
        let landing: Receipt<Landing> =
            serde_json::from_value(owned.get(Landing::FILE)?.clone()).ok()?;
        let vote: Receipt<Vote> = serde_json::from_value(owned.get(Vote::FILE)?.clone()).ok()?;
        if landing.common.state != "handed over"
            || !same_repository(&landing.common.repository, ctx.slug)
            || landing.detail.number != number
            || landing.detail.reviewed_head != head
            || landing.detail.merge_commit.is_some()
            || landing.detail.merge_run_id.is_some()
            || landing.detail.merge_time.is_some()
            || vote.common.state != "accepted"
            || vote.common.time > landing.common.time
            || vote.detail.head != head
            || vote.detail.basis["head"] != head
            || !same_binding(&vote, &landing)
            || vote.detail.seats.is_empty()
            || !vote.detail.waiting.is_empty()
        {
            return None;
        }
        let reviews = votes::bound(&state, &vote)?;
        let prior = chain_record::read::<LandingQueue>(&state, run).ok()?;
        if let Some(row) = &prior {
            let owned = chain_record::owned(&state, run, true);
            let local: Receipt<LandingQueue> =
                serde_json::from_value(owned.get(LandingQueue::FILE)?.clone()).ok()?;
            if &local != row
                || !same_binding(row, &landing)
                || row.detail.landing.number != number
                || row.detail.landing.reviewed_head != head
                || !matches!(row.common.state.as_str(), "queued" | "merged")
            {
                return None;
            }
        }
        Some(Self {
            landing,
            vote,
            reviews,
            prior,
        })
    }

    pub(super) fn find(
        ctx: &Ctx<'_>,
        claims: &[Claim],
        number: u64,
        head: &str,
    ) -> Result<Option<Self>, &'static str> {
        let mut matches = claims.iter().filter(|claim| claim.matches(number, head));
        match (matches.next(), matches.next()) {
            (None, _) => Ok(None),
            (Some(claim), None) => Self::read(ctx, &claim.run, number, head)
                .map(Some)
                .ok_or(REFUSAL),
            _ => Err(REFUSAL),
        }
    }

    pub(super) fn covers(&self, base: &str, keys: &[String]) -> bool {
        self.vote.detail.basis["base"] == base
            && self.vote.detail.seats.iter().all(|seat| seat.from == base)
            && keys.len() == self.landing.common.items.len()
            && self
                .landing
                .common
                .items
                .iter()
                .all(|item| keys.contains(&item.key))
    }

    pub(super) fn run(&self) -> &str {
        &self.landing.common.writer_run_id
    }

    pub(super) fn current(&self, ctx: &Ctx<'_>) -> bool {
        Self::read(
            ctx,
            self.run(),
            self.landing.detail.number,
            &self.landing.detail.reviewed_head,
        )
        .as_ref()
            == Some(self)
    }

    pub(super) fn sent(&self) -> bool {
        self.prior.is_some()
    }

    fn publish(
        &self,
        ctx: &Ctx<'_>,
        state: &str,
        mut landing: Landing,
    ) -> Result<(), &'static str> {
        if !self.current(ctx) {
            return Err(REFUSAL);
        }
        let root = super::state::run_state(ctx.home);
        let now = DateTime::from_timestamp(ctx.now, 0).ok_or(READBACK)?;
        let mut common = self.landing.common.clone();
        common.time = now;
        common.state = state.into();
        common.reason = None;
        landing.since = now;
        common.attempt = 1;
        if let Some(previous) = &self.prior {
            if previous.common.state == state {
                landing.since = previous.detail.landing.since;
                if previous.detail.landing == landing {
                    return chain_record::write(&root, previous).map_err(|_| READBACK);
                }
            }
            if previous.common.state == "merged" {
                return Err(READBACK);
            }
            common.attempt = previous.common.attempt.checked_add(1).ok_or(READBACK)?;
        }
        chain_record::write(
            &root,
            &Receipt {
                common,
                detail: LandingQueue { landing },
            },
        )
        .map_err(|_| READBACK)
    }
}

pub(super) fn local_record(dir: &Path, run: &str) -> Option<Value> {
    if dir.parent()?.is_symlink() || !fs::symlink_metadata(dir).ok()?.is_dir() {
        return None;
    }
    let row = record_file::read_json(&dir.join("record.json")).ok()?;
    (row["run_id"] == run
        && !review_signal::is_origin_copy(&row)
        && row.get("fetched_from").is_none())
    .then_some(row)
}

pub(super) enum Readback {
    Open,
    Queued,
    Merged(Landing),
}

impl Named {
    /// Read the live PR identity and its queue entry together. Persist only observations in act.
    pub(super) fn observe(
        &self,
        ctx: &Ctx<'_>,
        gh: &mut dyn Github,
        receipts: &mut Receipts,
        allow_open: bool,
    ) -> Result<Readback, &'static str> {
        let (owner, name) = ctx.slug.split_once('/').ok_or(READBACK)?;
        let mut landing = self.landing.detail.clone();
        let (number, head) = (landing.number, landing.reviewed_head.as_str());
        let query = format!(concat!(
            "query($owner:String!,$name:String!){{repository(owner:$owner,name:$name){{",
            "nameWithOwner pullRequest(number:{}){{number state baseRefName headRefOid ",
            "isCrossRepository isDraft mergeQueueEntry{{headCommit{{oid}}}} mergeCommit{{oid}} mergedAt",
            "}}}}}}"
        ), number);
        let reply = gh
            .graphql(&query, &[("owner", owner), ("name", name)])
            .map_err(|_| READBACK)?;
        let repo = &reply["data"]["repository"];
        let pull = &repo["pullRequest"];
        if reply.get("errors").is_some()
            || !repo["nameWithOwner"]
                .as_str()
                .is_some_and(|slug| same_repository(slug, ctx.slug))
            || pull["number"] != number
            || pull["headRefOid"] != head
            || pull["baseRefName"] != "main"
            || pull["isCrossRepository"] != false
        {
            return Err(REFUSAL);
        }
        match pull["state"].as_str() {
            Some("OPEN") if !allow_open => Ok(Readback::Open),
            Some("OPEN") if pull["isDraft"] == false => match pull.get("mergeQueueEntry") {
                Some(Value::Null) => Ok(Readback::Open),
                Some(entry) if entry.is_object() => {
                    let group = match entry.get("headCommit") {
                        Some(Value::Null) => None,
                        Some(commit) => Some(sha(&commit["oid"]).ok_or(READBACK)?),
                        None => return Err(READBACK),
                    };
                    if ctx.act {
                        if !self.current(ctx) {
                            return Err(REFUSAL);
                        }
                        if self
                            .prior
                            .as_ref()
                            .is_some_and(|row| row.common.state == "merged")
                        {
                            return Err(READBACK);
                        }
                        receipts
                            .observe(number, head, ctx.now, self.run(), group)
                            .map_err(|_| READBACK)?;
                        self.publish(ctx, "queued", landing)?;
                    }
                    Ok(Readback::Queued)
                }
                _ => Err(READBACK),
            },
            Some("MERGED") => {
                let merge = sha(&pull["mergeCommit"]["oid"]).ok_or(READBACK)?;
                if !receipts.observed(number, head, self.run(), merge) {
                    return Err(READBACK);
                }
                let run = pace::merge_run(gh, merge)
                    .map_err(|_| READBACK)?
                    .ok_or(READBACK)?;
                if run["status"] != "completed" {
                    return Err(READBACK);
                }
                match run["conclusion"].as_str() {
                    Some("success") => (),
                    Some(_) => return Err("merge-run-red"),
                    None => return Err(READBACK),
                }
                let id = run["id"].as_u64().filter(|id| *id > 0).ok_or(READBACK)?;
                let time = pull["mergedAt"]
                    .as_str()
                    .and_then(|time| time.parse::<DateTime<Utc>>().ok())
                    .filter(|time| *time >= self.landing.common.time)
                    .ok_or(READBACK)?;
                landing.merge_commit = Some(merge.into());
                landing.merge_run_id = Some(format!("run-{id}"));
                landing.merge_time = Some(time);
                if ctx.act {
                    self.publish(ctx, "merged", landing.clone())?;
                }
                Ok(Readback::Merged(landing))
            }
            _ => Err(REFUSAL),
        }
    }
}

fn sha(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|sha| valid_sha(sha) && !sha.bytes().any(|byte| byte.is_ascii_uppercase()))
}

pub(super) fn report_merge(row: &mut Value, landing: Landing) {
    row["merged"] = serde_json::json!(true);
    row["merge_commit"] = serde_json::json!(landing.merge_commit);
    row["merge_time"] = serde_json::json!(landing.merge_time);
    row["merge_run_id"] = serde_json::json!(landing.merge_run_id);
}

/// The open list drops PRs as they merge. Resolve their local handovers by number.
pub(super) fn reconcile_closed(
    ctx: &Ctx<'_>,
    gh: &mut dyn Github,
    claims: &[Claim],
    receipts: &mut Receipts,
    rows: &mut Vec<Value>,
) {
    let mut seen: std::collections::BTreeSet<_> =
        rows.iter().filter_map(|row| row["pr"].as_u64()).collect();
    for claim in claims {
        let Some((number, head)) = claim.number.zip(claim.handed_head.as_deref()) else {
            continue;
        };
        if !seen.insert(number) {
            continue;
        }
        let result = Named::find(ctx, claims, number, head)
            .and_then(|named| named.ok_or(REFUSAL))
            .and_then(|named| named.observe(ctx, gh, receipts, false));
        let mut row = serde_json::json!({
            "pr": number, "head": head, "in_queue": false, "queued": false, "refusals": [],
        });
        match result {
            Ok(Readback::Merged(landing)) => report_merge(&mut row, landing),
            Ok(Readback::Queued) => {
                row["in_queue"] = serde_json::json!(true);
                row["queued"] = serde_json::json!(true);
            }
            Ok(Readback::Open) => row["refusals"] = serde_json::json!([READBACK]),
            Err(reason) => row["refusals"] = serde_json::json!([reason]),
        }
        rows.push(row);
    }
}
