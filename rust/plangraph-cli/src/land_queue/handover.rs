//! Local batch handovers and their exact forge readback.
use super::{pace, state::Receipts, votes, Ctx};
use crate::ci_watch::github::{same_repository, Github};
use chrono::{DateTime, Utc};
use pg_worker_core::{
    lane_delete::valid_sha,
    run::{
        chain_record::{self, Admission, Landing, LandingQueue, Receipt, Step, Vote},
        record, record_file, review_signal,
    },
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::BTreeSet, fs, path::Path};

pub(super) const REFUSAL: &str = "handover";
const READBACK: &str = "merge-readback";

pub(super) struct Claim {
    run: String,
    pull: Option<(u64, String)>,
    repo: Option<String>,
    writer_head: Option<String>,
}

impl Claim {
    pub(super) fn read(state: &Path, run: &str, writer: &Value) -> Option<Self> {
        let dir = record::run_dir(state, run).ok()?;
        let chain = dir.join("chain");
        if !writer["batch_steps_file"].is_string()
            && ![Admission::FILE, Landing::FILE, Vote::FILE]
                .iter()
                .any(|file| chain.join(file).symlink_metadata().is_ok())
        {
            return None;
        }
        let landing = chain_record::read::<Landing>(state, run).unwrap_or_default();
        let vote = chain_record::read::<Vote>(state, run).ok().flatten();
        let admitted = chain_record::read::<Admission>(state, run).ok().flatten();
        Some(Self {
            run: run.into(),
            repo: admitted
                .map(|row| row.common.repository)
                .or_else(|| landing.as_ref().map(|row| row.common.repository.clone()))
                .or_else(|| vote.as_ref().map(|row| row.common.repository.clone())),
            pull: landing.map(|row| (row.detail.number, row.detail.reviewed_head)),
            writer_head: writer["final_head"]
                .as_str()
                .or_else(|| writer["head_sha"].as_str())
                .map(str::to_owned)
                .or_else(|| vote.map(|row| row.detail.head)),
        })
    }

    fn matches(&self, repo: &str, number: u64, head: &str) -> bool {
        same_repository(self.repo.as_deref().unwrap_or(repo), repo)
            && (self.writer_head.as_deref() == Some(head)
                || self
                    .pull
                    .as_ref()
                    .is_some_and(|(pr, handed)| *pr == number || handed == head))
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
    left.common.repository == right.common.repository
        && left.common.batch_id == right.common.batch_id
        && left.common.items == right.common.items
}

pub(super) enum Readback {
    Open,
    Queued,
    Merged(Landing),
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
        let landing = Receipt::<Landing>::deserialize(owned.get(Landing::FILE)?).ok()?;
        let vote = Receipt::<Vote>::deserialize(owned.get(Vote::FILE)?).ok()?;
        let admitted = Receipt::<Admission>::deserialize(owned.get(Admission::FILE)?).ok()?;
        if admitted.common.state != "admitted"
            || !same_binding(&admitted, &landing)
            || landing.common.state != "handed over"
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
            let local =
                Receipt::<LandingQueue>::deserialize(owned.get(LandingQueue::FILE)?).ok()?;
            if &local != row
                || !same_binding(row, &landing)
                || row.detail.landing.number != number
                || !matches!(row.common.state.as_str(), "queued" | "merged")
                || row.common.state == "merged" && row.detail.landing.reviewed_head != head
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
        let related = claims
            .iter()
            .filter(|claim| claim.matches(ctx.slug, number, head));
        let mut current = related
            .clone()
            .filter(|claim| claim.writer_head.as_deref() == Some(head));
        match (current.next(), current.next()) {
            (Some(claim), None) => Self::read(ctx, &claim.run, number, head)
                .map(Some)
                .ok_or(REFUSAL),
            (None, _) if related.count() == 0 => Ok(None),
            _ => Err(REFUSAL),
        }
    }

    pub(super) fn covers(&self, base: &str, keys: &[String]) -> bool {
        let items = &self.landing.common.items;
        self.vote.detail.basis["base"] == base
            && self.vote.detail.seats.iter().all(|seat| seat.from == base)
            && keys.len() == items.len()
            && items.iter().all(|item| keys.contains(&item.key))
    }

    pub(super) fn run(&self) -> &str {
        &self.landing.common.writer_run_id
    }

    pub(super) fn sent(&self) -> bool {
        self.prior.as_ref().is_some_and(|row| {
            row.detail.landing.reviewed_head == self.landing.detail.reviewed_head
        })
    }

    fn publish(
        &self,
        ctx: &Ctx<'_>,
        state: &str,
        mut landing: Landing,
    ) -> Result<(), &'static str> {
        if Self::read(ctx, self.run(), landing.number, &landing.reviewed_head).as_ref()
            != Some(self)
        {
            return Err(REFUSAL);
        }
        let root = super::state::run_state(ctx.home);
        let now = DateTime::from_timestamp(ctx.now, 0).ok_or(READBACK)?;
        let mut common = self.landing.common.clone();
        common.time = now;
        common.state = state.into();
        common.reason = None;
        common.attempt = 1;
        landing.since = now;
        if let Some(previous) = &self.prior {
            let old = &previous.detail.landing;
            if old.reviewed_head == landing.reviewed_head && previous.common.state == state {
                landing.since = old.since;
                if old == &landing {
                    return chain_record::write(&root, previous).map_err(|_| READBACK);
                }
            }
            if previous.common.state == "merged" {
                return Err(READBACK);
            }
            common.attempt = previous.common.attempt.checked_add(1).ok_or(READBACK)?;
        }
        let detail = LandingQueue { landing };
        chain_record::write(&root, &Receipt { common, detail }).map_err(|_| READBACK)
    }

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
        let owner = repo["nameWithOwner"].as_str().unwrap_or_default();
        if reply.get("errors").is_some()
            || !same_repository(owner, ctx.slug)
            || pull["number"] != number
            || pull["headRefOid"] != head
            || pull["baseRefName"] != "main"
            || pull["isCrossRepository"] != false
            || pull["state"] != "MERGED"
                && self
                    .prior
                    .as_ref()
                    .is_some_and(|row| row.common.state == "merged")
        {
            return Err(REFUSAL);
        }
        match pull["state"].as_str() {
            Some("OPEN") if !allow_open => Ok(Readback::Open),
            Some("OPEN") if pull["isDraft"] == false => {
                let entry = pull.get("mergeQueueEntry").ok_or(READBACK)?;
                if entry.is_null() {
                    return Ok(Readback::Open);
                }
                let commit = entry.get("headCommit").ok_or(READBACK)?;
                let group = if commit.is_null() {
                    None
                } else {
                    Some(sha(&commit["oid"]).ok_or(READBACK)?)
                };
                if ctx.act {
                    self.publish(ctx, "queued", landing.clone())?;
                    receipts
                        .observe(number, head, ctx.now, self.run(), group)
                        .map_err(|_| READBACK)?;
                }
                Ok(Readback::Queued)
            }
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
                let time = timestamp(&pull["mergedAt"])
                    .filter(|time| *time >= self.landing.common.time)
                    .ok_or(READBACK)?;
                let id = positive(&run["id"]).ok_or(READBACK)?;
                let attempt = positive(&run["run_attempt"]).ok_or(READBACK)?;
                let jobs = gh
                    .inventory(
                        &format!("actions/runs/{id}/attempts/{attempt}/jobs?per_page=100"),
                        "jobs",
                    )
                    .map_err(|_| READBACK)?;
                let mut gates = jobs.iter().filter(|job| job["name"] == "ci-gate");
                let gate = gates.next().ok_or(READBACK)?;
                if gates.next().is_some()
                    || gate["run_id"] != id
                    || gate["head_sha"] != merge
                    || gate
                        .get("run_attempt")
                        .is_some_and(|actual| *actual != attempt)
                    || positive(&gate["id"]).is_none()
                    || gate["status"] != "completed"
                    || gate["conclusion"] != "success"
                    || timestamp(&gate["completed_at"]).is_none_or(|end| end >= time)
                {
                    return Err(READBACK);
                }
                landing.merge_commit = Some(merge.into());
                landing.merge_run_id = Some(format!("run-ci{id}a{attempt}"));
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

fn timestamp(value: &Value) -> Option<DateTime<Utc>> {
    value.as_str()?.parse().ok()
}

fn positive(value: &Value) -> Option<u64> {
    value.as_u64().filter(|n| *n > 0)
}

fn sha(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|sha| valid_sha(sha) && !sha.bytes().any(|byte| byte.is_ascii_uppercase()))
}

pub(super) fn report_merge(row: &mut Value, landing: Landing) {
    row["merged"] = json!(true);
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
    let mut seen: BTreeSet<_> = rows.iter().filter_map(|row| row["pr"].as_u64()).collect();
    let heads: BTreeSet<_> = claims
        .iter()
        .filter_map(|claim| {
            let (number, head) = claim.pull.as_ref()?;
            let (number, head) = (*number, head.as_str());
            (claim.matches(ctx.slug, number, head) && !seen.contains(&number))
                .then_some((number, head))
        })
        .collect();
    // Rotate the bounded closed-PR reads so a stuck oldest PR cannot starve later ones.
    let start = (ctx.now.div_euclid(60).unsigned_abs() as usize)
        .checked_rem(heads.len())
        .unwrap_or_default();
    let window = heads.iter().cycle().skip(start).take(heads.len().min(8));
    for &(number, head) in window {
        if !seen.insert(number) {
            continue;
        }
        let result = Named::find(ctx, claims, number, head)
            .and_then(|named| named.ok_or(REFUSAL))
            .and_then(|named| named.observe(ctx, gh, receipts, false));
        let mut row = json!({"pr": number, "head": head, "in_queue": false,
            "queued": false, "refusals": []});
        match result {
            Ok(Readback::Merged(landing)) => report_merge(&mut row, landing),
            Ok(_) => row["refusals"] = json!([READBACK]),
            Err(reason) => row["refusals"] = json!([reason]),
        }
        rows.push(row);
    }
}
