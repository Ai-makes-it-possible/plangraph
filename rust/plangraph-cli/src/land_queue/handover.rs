//! Reconcile named writer handovers against GitHub, and publish controller-owned outcomes.
use super::{
    collect::{Candidate, Sources},
    Ctx, World,
};
use crate::{ci_watch::github::Github, pull_requests::listing};
use chrono::{DateTime, Utc};
use pg_worker_core::{
    github_checks::{self, CheckEvidence, Gate},
    run::chain_record::{self, Landing, LandingQueue, Pick, Receipt},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
};

struct GroupFailure {
    run: Option<u64>,
    tests: Vec<String>,
    check: Option<CheckEvidence>,
}

enum Observation {
    Pending,
    Report(Value),
    Moved(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Selection {
    None,
    Invalid,
    Pull(u64),
    Batches,
}

pub(super) const INVALID_SELECTION: &str =
    "PG_LAND_QUEUE_ACT_PR requires one positive PR number or batches";

impl Selection {
    pub(super) fn parse(value: Option<&str>) -> Result<Self, String> {
        match value {
            None => Ok(Self::None),
            Some("batches") => Ok(Self::Batches),
            Some(value) => value
                .parse::<u64>()
                .ok()
                .filter(|number| *number > 0 && value.bytes().all(|byte| byte.is_ascii_digit()))
                .map(Self::Pull)
                .ok_or_else(|| INVALID_SELECTION.into()),
        }
    }

    /// An unset selector leaves the usual eligible PR set intact.
    pub(super) fn allows(&self, number: u64, head: &str, handed: &Handovers) -> bool {
        match self {
            Self::None => true,
            Self::Invalid => false,
            Self::Pull(pr) => *pr == number,
            Self::Batches => handed
                .get(&number)
                .is_some_and(|row| row.picked && row.receipt.detail.reviewed_head == head),
        }
    }

    /// Explain why a named handover remains in shadow under the batch selector.
    pub(super) fn missing_pick(&self, number: u64, head: &str, handed: &Handovers) -> bool {
        *self == Self::Batches
            && handed
                .get(&number)
                .is_some_and(|row| !row.picked && row.receipt.detail.reviewed_head == head)
    }

    /// A numbered trial can proceed only when every unreadable handover names another PR.
    pub(super) fn blocked_by_handover(self, unread: &[String]) -> bool {
        unread.iter().any(|source| {
            matches!(source.as_str(), "batch-handover" | "batch-handovers")
                || source
                    .strip_prefix("handover-pr-")
                    .is_some_and(|number| match self {
                        Self::Pull(pr) => number.parse::<u64>() == Ok(pr),
                        _ => true,
                    })
        })
    }
}

pub(super) type Handovers = BTreeMap<u64, Named>;

pub(super) struct Named {
    receipt: Receipt<Landing>,
    picked: bool,
    prior: Option<Receipt<LandingQueue>>,
    read_error: Option<String>,
    observed_pull: Option<Value>,
    stable_head: bool,
}

pub(super) fn read(
    ctx: &Ctx<'_>,
    gh: &mut dyn Github,
    unread: &mut Vec<String>,
    failures: &mut Vec<Value>,
    moves: &mut Vec<Value>,
) -> Result<Handovers, String> {
    let state = ctx.run_state;
    let mut rows = Handovers::new();
    let mut by_pr = BTreeMap::<u64, Vec<Named>>::new();
    let paths = match fs::read_dir(state.join("runs")) {
        Ok(paths) => paths,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(rows),
        Err(error) => return Err(error.to_string()),
    };
    for path in paths {
        let result = path
            .map_err(|error| error.to_string())
            .and_then(|entry| read_run(ctx, state, &entry.path()));
        match result {
            Ok(Some(named)) if !named.ended() => by_pr
                .entry(named.receipt.detail.number)
                .or_default()
                .push(named),
            Ok(_) => {}
            Err(error) => {
                eprintln!(
                    "land-queue: unreadable handover: {}",
                    crate::pull_requests::public(&error, ctx.home)
                );
                unread.push("batch-handover".into());
            }
        }
    }
    let last = last_live_tick(ctx);
    for (number, mut handovers) in by_pr {
        let compare = handovers.len() > 1
            && ctx.act
            && ctx.unread.is_empty()
            && (ctx.selection == Selection::Batches || ctx.selection.allows(number, "", &rows));
        let (pull, stable) =
            if compare && !handovers.iter().any(|named| named.saved_merge().is_some()) {
                let named = &handovers[0];
                let observations = named.git_hub_pull(ctx, gh).and_then(|first| {
                    let latest = named.git_hub_pull(ctx, gh)?;
                    let stable = first["head"]["sha"] == latest["head"]["sha"];
                    Ok((Some(latest), stable))
                });
                match observations {
                    Ok(observed) => observed,
                    Err(error) => {
                        failures.push(named.unreadable(ctx, &error, unread));
                        continue;
                    }
                }
            } else {
                (None, true)
            };
        if compare {
            handovers.sort_by(|a, b| {
                let order = |named: &Named| {
                    (
                        named.saved_merge().is_some(),
                        named.settled().is_none(),
                        pull.as_ref()
                            .is_some_and(|pull| pull["head"]["sha"] == named.head()),
                        named.read_error.is_none(),
                        named.picked,
                        named.receipt.common.time,
                    )
                };
                order(a).cmp(&order(b)).then_with(|| {
                    a.receipt
                        .common
                        .writer_run_id
                        .cmp(&b.receipt.common.writer_run_id)
                })
            });
        } else {
            handovers.sort_by_key(|named| named.receipt.common.time);
        }
        let mut winner = handovers
            .pop()
            .expect("nonempty handovers for a pull request");
        for older in handovers {
            if let Some(error) = &older.read_error {
                let _ = older.unreadable(ctx, error, unread);
                continue;
            }
            if !compare || !stable || older.settled().is_some() {
                continue;
            }
            if let Some(head) = pull
                .as_ref()
                .and_then(|pull| pull["head"]["sha"].as_str())
                .filter(|head| *head != older.head())
            {
                moves.push(older.observe_move(ctx, head, last.as_ref(), unread));
            } else if older.head() == winner.head() || winner.saved_merge().is_some() {
                let enabled = match ctx.selection {
                    Selection::Batches => older.picked,
                    selection => selection.allows(number, older.head(), &rows),
                };
                if enabled {
                    if let Err(error) = older.refused(ctx, "superseded") {
                        let _ = older.unreadable(ctx, &error, unread);
                    }
                }
            }
        }
        winner.observed_pull = pull;
        winner.stable_head = stable;
        rows.insert(number, winner);
    }
    Ok(rows)
}

/// Treat a present but untrustworthy handover as unreadable, including a dangling link.
fn read_run(
    ctx: &Ctx<'_>,
    state: &std::path::Path,
    path: &std::path::Path,
) -> Result<Option<Named>, String> {
    match fs::symlink_metadata(path.join("chain/landing.json")) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    }
    let run = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("invalid handover run directory")?;
    let record = pg_worker_core::run::record_file::read_json(&path.join("record.json"))
        .map_err(|_| format!("handover {run} has no readable writer record"))?;
    if record["run_id"] != run || record["role"] != "implement" {
        return Err(format!("handover {run} does not belong to the writer"));
    }
    let owner = chain_record::writer_owner(&record).map_err(|error| error.to_string())?;
    let receipt = chain_record::read_bound::<Landing>(state, run, owner)
        .map_err(|error| format!("handover {run}: {error}"))?
        .ok_or("handover disappeared while reading it")?;
    if receipt.common.state != "handed over"
        || !receipt.common.repository.eq_ignore_ascii_case(ctx.slug)
    {
        return Ok(None);
    }
    if record["final_head"] != receipt.detail.reviewed_head {
        // A stale handover cannot control a newer head of the same writer.
        return Ok(None);
    }
    let mut read_error = None;
    let prior =
        chain_record::read_bound::<LandingQueue>(state, run, None).unwrap_or_else(|error| {
            read_error = Some(format!("handover {run} queue receipt: {error}"));
            None
        });
    let picked = if ctx.selection == Selection::Batches {
        chain_record::read_bound::<Pick>(state, run, owner)
            .unwrap_or_else(|error| {
                read_error = Some(format!("handover {run} pick receipt: {error}"));
                None
            })
            .is_some_and(|pick| {
                pick.common.state == "picked"
                    && !pick.detail.start_given_by.trim().is_empty()
                    && pick.common.batch_id == receipt.common.batch_id
                    && pick.common.repository == receipt.common.repository
                    && pick.common.items == receipt.common.items
            })
    } else {
        false
    };
    Ok(Some(Named {
        receipt,
        picked,
        prior,
        read_error,
        observed_pull: None,
        stable_head: true,
    }))
}

impl Named {
    /// This receipt belongs to one writer run and covers one reviewed head of its PR.
    pub(super) fn run_for_head(&self, head: &str) -> Option<&str> {
        (self.head() == head && self.settled().is_none())
            .then_some(self.receipt.common.writer_run_id.as_str())
    }

    /// Use controller evidence only for this batch, pull request and reviewed head.
    fn prior_for_head(&self, head: &str) -> Option<&Receipt<LandingQueue>> {
        self.prior.as_ref().filter(|row| {
            row.common.repository == self.receipt.common.repository
                && row.common.batch_id == self.receipt.common.batch_id
                && row.common.items == self.receipt.common.items
                && row.detail.landing.reviewed_head == head
                && row.detail.landing.number == self.receipt.detail.number
        })
    }

    /// A settled handover cannot supply authority for another enqueue.
    fn settled(&self) -> Option<&Receipt<LandingQueue>> {
        self.prior_for_head(self.head())
            .filter(|row| matches!(row.common.state.as_str(), "merged" | "refused" | "ended"))
    }

    /// An ended handover has no authority over the pull request or a replacement run.
    fn ended(&self) -> bool {
        self.settled()
            .is_some_and(|row| row.common.state == "ended")
    }

    /// Recover the original enqueue time for the exact head.
    pub(super) fn queued_at(&self, head: &str) -> Option<i64> {
        self.prior_for_head(head)
            .filter(|row| row.common.state == "queued")
            .map(|row| row.common.time.timestamp())
    }

    fn head(&self) -> &str {
        &self.receipt.detail.reviewed_head
    }

    /// Reuse a merge observed for this exact handover.
    fn saved_merge(&self) -> Option<&Landing> {
        self.prior_for_head(self.head())
            .filter(|row| row.common.state == "merged")
            .map(|row| &row.detail.landing)
    }

    fn enabled(&self, ctx: &Ctx<'_>, handed: &Handovers) -> bool {
        ctx.act
            && (ctx
                .selection
                .allows(self.receipt.detail.number, self.head(), handed)
                || ctx.selection == Selection::Batches && self.saved_merge().is_some())
    }

    fn now(ctx: &Ctx<'_>) -> DateTime<Utc> {
        DateTime::from_timestamp(ctx.now, 0).unwrap_or_else(Utc::now)
    }

    fn publish(
        &self,
        ctx: &Ctx<'_>,
        state: &str,
        reason: Option<&str>,
        landing: Landing,
    ) -> Result<DateTime<Utc>, String> {
        self.publish_queue(
            ctx,
            state,
            reason,
            LandingQueue {
                landing,
                replacement_head: None,
            },
        )
    }

    /// Persist a controller observation of the original handover.
    fn publish_queue(
        &self,
        ctx: &Ctx<'_>,
        state: &str,
        reason: Option<&str>,
        mut detail: LandingQueue,
    ) -> Result<DateTime<Utc>, String> {
        let mut common = self.receipt.common.clone();
        let previous = self.prior.as_ref();
        detail.landing.since = previous
            .filter(|row| {
                row.common.state == state
                    && row.common.reason.as_deref() == reason
                    && row.detail.landing.reviewed_head == detail.landing.reviewed_head
                    && row.detail.landing.number == detail.landing.number
            })
            .map_or_else(|| Self::now(ctx), |row| row.detail.landing.since);
        if previous.is_some_and(|row| {
            row.common.state == state
                && row.common.reason.as_deref() == reason
                && row.detail == detail
        }) {
            return Ok(detail.landing.since);
        }
        common.time = Self::now(ctx);
        common.state = state.into();
        common.reason = reason.map(str::to_owned);
        common.attempt = previous
            .map_or(Some(1), |row| row.common.attempt.checked_add(1))
            .ok_or("landing queue attempt overflow")?;
        let since = detail.landing.since;
        chain_record::write(ctx.run_state, &Receipt { common, detail })
            .map_err(|error| error.to_string())?;
        Ok(since)
    }

    fn row(&self, refusal: Option<&str>, queued: bool) -> Value {
        json!({"pr":self.receipt.detail.number,"head":self.head(),"act":true,
            "queued":queued,"in_queue":queued,"refusals":refusal.into_iter().collect::<Vec<_>>()})
    }

    /// Leave a move in the tick so the next live tick can confirm it.
    fn moved_row(&self, replacement_head: &str) -> Value {
        let mut row = self.row(Some("head-moved"), false);
        row["moved_handover"] = json!(self.receipt.common.writer_run_id);
        row["replacement_head"] = json!(replacement_head);
        row
    }

    /// End this run only when the previous live tick saw the same replacement.
    fn observe_move(
        &self,
        ctx: &Ctx<'_>,
        head: &str,
        last: Option<&Value>,
        unread: &mut Vec<String>,
    ) -> Value {
        let run = self.receipt.common.writer_run_id.as_str();
        let repeated = ["pulls", "handover_moves"]
            .into_iter()
            .filter_map(|key| last.and_then(|tick| tick[key].as_array()))
            .flatten()
            .any(|row| {
                row["pr"] == self.receipt.detail.number
                    && row["head"] == self.head()
                    && row["moved_handover"] == run
                    && row["replacement_head"] == head
            });
        if repeated {
            let result = self.publish_queue(
                ctx,
                "ended",
                Some("head-moved"),
                LandingQueue {
                    landing: self.receipt.detail.clone(),
                    replacement_head: Some(head.into()),
                },
            );
            if let Err(error) = result {
                return self.unreadable(ctx, &error, unread);
            }
        }
        self.moved_row(head)
    }

    fn unreadable(&self, ctx: &Ctx<'_>, error: &str, unread: &mut Vec<String>) -> Value {
        unread.push(format!("handover-pr-{}", self.receipt.detail.number));
        let mut row = self.row(Some("unreadable"), false);
        row["detail"] = json!(crate::pull_requests::public(error, ctx.home));
        row
    }

    fn refused(&self, ctx: &Ctx<'_>, reason: &str) -> Result<Value, String> {
        self.refusal(ctx, reason, self.receipt.detail.clone())
    }

    fn refusal(&self, ctx: &Ctx<'_>, reason: &str, detail: Landing) -> Result<Value, String> {
        let since = self.publish(ctx, "refused", Some(reason), detail)?;
        let mut row = self.row(Some(reason), false);
        row["refusal_since"][reason] = json!(since.timestamp());
        Ok(row)
    }

    fn git_hub_pull(&self, ctx: &Ctx<'_>, gh: &mut dyn Github) -> Result<Value, String> {
        let number = self.receipt.detail.number;
        let pull = gh.value(&format!("pulls/{number}"))?;
        let repo = |value: &Value| {
            value
                .as_str()
                .is_some_and(|slug| slug.eq_ignore_ascii_case(ctx.slug))
        };
        if pull["number"] != number
            || !repo(&pull["base"]["repo"]["full_name"])
            || !pull["base"]["ref"]
                .as_str()
                .is_some_and(|base| !base.is_empty())
            || !repo(&pull["head"]["repo"]["full_name"])
            || !pull["head"]["sha"]
                .as_str()
                .is_some_and(pg_worker_core::lane_delete::valid_sha)
            || !matches!(pull["state"].as_str(), Some("open" | "closed"))
            || !pull["merged"].is_boolean()
        {
            return Err(format!(
                "unreadable exact forge identity for pull request #{number}"
            ));
        }
        Ok(pull)
    }

    fn queued(
        &self,
        ctx: &Ctx<'_>,
        sources: &mut Sources,
        group: Option<&str>,
    ) -> Result<(), String> {
        let number = self.receipt.detail.number;
        if let Some(group) = group {
            sources
                .receipts
                .observe_group(number, self.head(), ctx.now, group)?;
        } else if !sources.receipts.sent(number, self.head()) {
            sources
                .receipts
                .set(number, self.head(), ctx.now, super::state::Sent::Sent)?;
        }
        self.publish(ctx, "queued", None, self.receipt.detail.clone())
            .map(drop)
    }

    fn merged(&self, ctx: &Ctx<'_>, world: &mut World<'_>, pull: &Value) -> Result<Value, String> {
        let mut detail = self.receipt.detail.clone();
        let merge = pull["merge_commit_sha"]
            .as_str()
            .ok_or("merged pull request lacks its merge commit")?;
        let at = pull["merged_at"]
            .as_str()
            .ok_or("merged pull request lacks its merge time")?;
        let run = merge_run(world.gh, merge)?
            .filter(|run| run["status"] == "completed" && run["conclusion"] == "success")
            .ok_or("merged pull request lacks a successful run for its merge commit")?;
        detail.merge_run_id = Some(format!("run-{}", run_id(&run)?));
        detail.merge_commit = Some(merge.into());
        detail.merge_time = Some(
            DateTime::parse_from_rfc3339(at)
                .map_err(|error| error.to_string())?
                .with_timezone(&Utc),
        );
        self.publish(ctx, "merged", None, detail)?;
        let mut row = self.row(None, false);
        row["merged"] = json!(true);
        row["merge_commit"] = json!(merge);
        row["merge_time"] = json!(at);
        Ok(row)
    }

    fn forge_state(
        &self,
        ctx: &Ctx<'_>,
        world: &mut World<'_>,
        sources: &mut Sources,
        observed: Option<&Value>,
    ) -> Result<Observation, String> {
        if let Some(prior) = self.saved_merge() {
            let mut row = self.row(None, false);
            row["merged"] = json!(true);
            row["merge_commit"] = json!(prior.merge_commit);
            row["merge_time"] = json!(prior.merge_time);
            return Ok(Observation::Report(row));
        }
        let fresh;
        let pull = match observed {
            Some(pull) => pull,
            None => {
                fresh = self.git_hub_pull(ctx, world.gh)?;
                &fresh
            }
        };
        let head = pull["head"]["sha"]
            .as_str()
            .ok_or("missing pull request head")?;
        if head != self.head() {
            return Ok(Observation::Moved(head.into()));
        }
        let number = self.receipt.detail.number;
        if let Some(at) = self.queued_at(self.head()) {
            if !sources.receipts.sent(number, self.head()) {
                sources
                    .receipts
                    .set(number, self.head(), at, super::state::Sent::Sent)?;
            }
        }
        if pull["base"]["ref"] != "main" {
            return self.refused(ctx, "base").map(Observation::Report);
        }
        if pull["merged"] == true {
            return self.merged(ctx, world, pull).map(Observation::Report);
        }
        if pull["state"] == "closed" {
            return self.refused(ctx, "closed").map(Observation::Report);
        }
        if pull["draft"] == true {
            return self.refused(ctx, "draft").map(Observation::Report);
        }
        if pull["draft"] != false {
            return Err("unreadable pull request draft state".into());
        }
        if let Some(entry) = sources.queue.get(&number) {
            if entry.head != self.head() {
                return Err("merge queue entry names another pull request head".into());
            }
            let group = entry.group.clone();
            self.queued(ctx, sources, group.as_deref())?;
            return Ok(Observation::Report(self.row(None, true)));
        }
        let observed = sources.receipts.merge_group(number, self.head());
        let observed_result = observed.map_or(Ok(None), |group| {
            Self::group_failure(world, sources, group, None)
        });
        let replacement_result = self.replacement_failure(world, sources, observed);
        let GroupFailure { run, tests, check } = match (observed_result, replacement_result) {
            (Ok(Some(failure)), _) | (_, Ok(Some(failure))) => failure,
            (Err(error), _) | (_, Err(error)) => return Err(error),
            (Ok(None), Ok(None)) => return Ok(Observation::Pending),
        };
        let mut detail = self.receipt.detail.clone();
        detail.merge_run_id = run.map(|id| format!("run-{id}"));
        let mut row = self.refusal(ctx, "merge-run-red", detail)?;
        if let Some(id) = run {
            row["merge_run"] = json!(id);
        }
        if let Some(check) = check {
            row["ci_failure"] = json!(check);
        }
        row["failed_tests"] = json!(tests);
        Ok(Observation::Report(row))
    }

    fn replacement_failure(
        &self,
        world: &mut World<'_>,
        sources: &Sources,
        observed: Option<&str>,
    ) -> Result<Option<GroupFailure>, String> {
        let number = self.receipt.detail.number;
        let Some(sent) = sources
            .receipts
            .sent_at(number, self.head())
            .or_else(|| self.queued_at(self.head()))
        else {
            return Ok(None);
        };
        let mut unreadable = None;
        for replacement in dropped_runs(world.gh, number, sent)? {
            let failure = (|| {
                let group = replacement["head_sha"]
                    .as_str()
                    .filter(|head| pg_worker_core::lane_delete::valid_sha(head))
                    .ok_or("invalid dropped merge group commit")?;
                if observed == Some(group) {
                    return Ok(None);
                }
                let commit = world.gh.value(&format!("commits/{group}"))?;
                let parents = commit["parents"]
                    .as_array()
                    .filter(|parents| commit["sha"] == group && parents.len() == 2)
                    .ok_or("unreadable dropped merge group commit")?;
                if parents[1]["sha"] != self.head() {
                    return Ok(None);
                }
                Self::group_failure(world, sources, group, Some(&replacement))
            })();
            match failure {
                Ok(Some(failure)) => return Ok(Some(failure)),
                Ok(None) => {}
                Err(error) => unreadable = Some(error),
            }
        }
        unreadable.map_or(Ok(None), Err)
    }

    fn group_failure(
        world: &mut World<'_>,
        sources: &Sources,
        group: &str,
        replacement: Option<&Value>,
    ) -> Result<Option<GroupFailure>, String> {
        if !pg_worker_core::lane_delete::valid_sha(group) {
            return Err("invalid merge group commit".into());
        }
        let mut evidence = None;
        let gate = github_checks::gates_with_checks(
            |endpoint, field| world.gh.pages(endpoint, field),
            group,
            &sources.required,
            |row| evidence = CheckEvidence::from_observation(row),
        )?;
        let (run, tests, check) = if let Gate::Red(context) = gate {
            (
                replacement.map(run_id).transpose()?,
                vec![context],
                evidence,
            )
        } else {
            let queried;
            let run = if let Some(run) = replacement {
                Some(run)
            } else {
                queried = merge_run(world.gh, group)?;
                queried.as_ref()
            };
            let Some(run) =
                run.filter(|run| run["status"] == "completed" && run["conclusion"] == "failure")
            else {
                return Ok(None);
            };
            let id = run_id(run)?;
            let jobs = world.gh.pages(
                &format!("actions/runs/{id}/jobs?per_page=100"),
                Some("jobs"),
            )?;
            let tests = jobs
                .iter()
                .filter(|job| job["conclusion"] == "failure")
                .filter_map(|job| job["name"].as_str().map(str::to_owned))
                .collect();
            (Some(id), tests, None)
        };
        Ok(Some(GroupFailure { run, tests, check }))
    }
}

/// A group can be built and removed between ticks. Link its run to the enqueue and
/// require the exact reviewed commit as its PR-side parent before taking its result.
fn dropped_runs(gh: &mut dyn Github, number: u64, sent: i64) -> Result<Vec<Value>, String> {
    use crate::ci_watch::queue_runs::{created, merge_pull_number};
    let sent_at = DateTime::<Utc>::from_timestamp(sent, 0).ok_or("invalid enqueue time")?;
    let endpoint = format!(
        "actions/runs?event=merge_group&created=%3E%3D{}&per_page=100",
        sent_at.format("%Y-%m-%dT%H:%M:%SZ")
    );
    let mut runs = gh.pages(&endpoint, Some("workflow_runs"))?;
    runs.sort_by_key(|run| std::cmp::Reverse((created(run), run["id"].as_u64())));
    runs.retain(|run| {
        run["event"] == "merge_group"
            && run["path"] == super::pace::WORKFLOW
            && merge_pull_number(run) == Some(number)
            && created(run).is_some_and(|time| time >= sent)
    });
    Ok(runs)
}

fn run_id(run: &Value) -> Result<u64, String> {
    run["id"]
        .as_u64()
        .filter(|id| *id > 0)
        .ok_or_else(|| "merge group run has no ID".into())
}

fn merge_run(gh: &mut dyn Github, group: &str) -> Result<Option<Value>, String> {
    if !pg_worker_core::lane_delete::valid_sha(group) {
        return Err("invalid merge group commit".into());
    }
    Ok(super::pace::merge_run(gh, group)?.filter(|run| run["head_sha"] == group))
}

/// Load the preceding live tick for handover confirmations in act mode.
fn last_live_tick(ctx: &Ctx<'_>) -> Option<Value> {
    ctx.act
        .then(|| super::state::live_observation(&super::state::dir(ctx.home)))
        .flatten()
}

/// Observe the selected handovers before judging candidates for admission.
pub(super) fn observe(
    ctx: &Ctx<'_>,
    world: &mut World<'_>,
    sources: &mut Sources,
    handed: &Handovers,
    candidates: &[Candidate],
    rows: &mut Vec<Value>,
    unread: &mut Vec<String>,
) -> BTreeSet<u64> {
    let mut observed: BTreeSet<_> = rows.iter().filter_map(|row| row["pr"].as_u64()).collect();
    let last = last_live_tick(ctx);
    for (&number, handover) in handed {
        if let Some(error) = handover
            .read_error
            .as_ref()
            .filter(|_| handover.saved_merge().is_none())
        {
            let row = handover.unreadable(ctx, error, unread);
            if ctx.act && (ctx.selection == Selection::Batches || handover.enabled(ctx, handed)) {
                rows.push(row);
                observed.insert(number);
            }
            continue;
        }
        if !handover.enabled(ctx, handed) {
            continue;
        }
        let settled = handover.settled();
        let row = match handover.forge_state(ctx, world, sources, handover.observed_pull.as_ref()) {
            Ok(Observation::Pending) => {
                let refusal = settled
                    .and_then(|prior| prior.common.reason.as_deref())
                    .or_else(|| {
                        candidates
                            .iter()
                            .any(|row| row.number == number && row.head != handover.head())
                            .then_some("head-moved")
                    });
                let Some(refusal) = refusal else { continue };
                handover.row(Some(refusal), false)
            }
            Ok(Observation::Report(row)) => row,
            Ok(Observation::Moved(head)) if handover.stable_head => {
                handover.observe_move(ctx, &head, last.as_ref(), unread)
            }
            Ok(Observation::Moved(_)) => handover.row(Some("head-moved"), false),
            Err(error) => handover.unreadable(ctx, &error, unread),
        };
        rows.push(row);
        observed.insert(number);
    }
    observed
}

/// Mutation success is provisional until GitHub returns the entry for the reviewed head.
pub(super) fn read_back(
    ctx: &Ctx<'_>,
    world: &mut World<'_>,
    handed: &Handovers,
    sources: &mut Sources,
    rows: &mut [Value],
    unread: &mut Vec<String>,
) {
    let named = rows
        .iter_mut()
        .filter_map(|row| {
            let handover = handed.get(&row["pr"].as_u64()?)?;
            let read_back = row["act"] == true && row["queued"] == true && row["in_queue"] != true;
            (read_back && row["head"] == handover.head()).then_some((row, handover))
        })
        .collect::<Vec<_>>();
    if named.is_empty() {
        return;
    }
    let queue = listing::merge_queue_heads(world.gh, ctx.slug);
    let queue = queue.map(|queue| sources.queue = queue);
    if queue.is_err() {
        unread.push("merge-queue-read-back".into());
    }
    for (row, handover) in named {
        match &queue {
            Ok(_) => match handover.forge_state(ctx, world, sources, None) {
                Ok(Observation::Report(observed)) => {
                    *row = observed;
                    continue;
                }
                Ok(Observation::Moved(head)) => {
                    *row = handover.moved_row(&head);
                    continue;
                }
                Ok(Observation::Pending) => {}
                Err(error) => *row = handover.unreadable(ctx, &error, unread),
            },
            Err(error) => row["detail"] = json!(crate::pull_requests::public(error, ctx.home)),
        }
        row["queued"] = json!(false);
        row["refusals"] = json!(["queue-read-back"]);
    }
}

pub(super) fn record_unreadable(
    ctx: &Ctx<'_>,
    handed: &Handovers,
    unread: &[String],
    rows: &mut Vec<Value>,
) {
    if unread.is_empty() {
        return;
    }
    if let Selection::Pull(number) = ctx.selection {
        if !handed.contains_key(&number) && !rows.iter().any(|row| row["pr"] == number) {
            rows.push(json!({"pr":number,"head":null,"act":ctx.act,"queued":false,
                "in_queue":false,"refusals":["unreadable"],"detail":unread}));
        }
    }
    for (&number, handover) in handed {
        if !handover.enabled(ctx, handed) || rows.iter().any(|row| row["pr"] == number) {
            continue;
        }
        let mut row = handover.row(Some("unreadable"), false);
        row["detail"] = json!(unread);
        rows.push(row);
    }
}

#[cfg(test)]
#[test]
fn the_named_pull_request_setting_is_parsed_as_one_number_or_batches() {
    let scope = Selection::parse(Some("19")).unwrap();
    assert!(scope.allows(19, "fixture", &Handovers::new()));
    assert!(!scope.allows(20, "fixture", &Handovers::new()));
    assert!(!Selection::Batches.allows(19, "fixture", &Handovers::new()));
    for wrong in ["", "0", "19,20", "19 20", "invalid"] {
        assert!(Selection::parse(Some(wrong))
            .unwrap_err()
            .contains("PG_LAND_QUEUE_ACT_PR"));
    }
}

#[cfg(all(test, unix))]
#[path = "handover_tests.rs"]
mod tests;
