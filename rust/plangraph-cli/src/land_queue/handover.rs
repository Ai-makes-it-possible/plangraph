//! Reconcile named writer handovers against GitHub, and publish controller-owned outcomes.
use super::{collect::Sources, Ctx, World};
use crate::{ci_watch::github::Github, pull_requests::listing};
use chrono::{DateTime, Utc};
use pg_worker_core::run::chain_record::{self, Landing, LandingQueue, Pick, Receipt};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::PathBuf,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Selection {
    None,
    Pull(u64),
    Batches,
    #[cfg(test)]
    All,
}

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
                .ok_or_else(|| {
                    "PG_LAND_QUEUE_ACT_PR requires one positive PR number or batches".into()
                }),
        }
    }

    pub(super) fn allows(&self, number: u64, head: &str, handed: &Handovers) -> bool {
        match self {
            Self::None => false,
            Self::Pull(pr) => *pr == number,
            Self::Batches => handed
                .get(&number)
                .is_some_and(|row| row.picked && row.receipt.detail.reviewed_head == head),
            #[cfg(test)]
            Self::All => true,
        }
    }
}

pub(super) type Handovers = BTreeMap<u64, Named>;

pub(super) struct Named {
    receipt: Receipt<Landing>,
    picked: bool,
    prior: Option<Receipt<LandingQueue>>,
}

fn run_state(ctx: &Ctx<'_>) -> PathBuf {
    ctx.home.join(".local/state/plangraph")
}

pub(super) fn read(ctx: &Ctx<'_>) -> Result<Handovers, String> {
    let state = run_state(ctx);
    let mut rows = Handovers::new();
    let paths = match fs::read_dir(state.join("runs")) {
        Ok(paths) => paths,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(rows),
        Err(error) => return Err(error.to_string()),
    };
    for path in paths {
        let path = path.map_err(|error| error.to_string())?.path();
        if !path
            .join("chain/landing.json")
            .try_exists()
            .map_err(|error| error.to_string())?
        {
            continue;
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
        let receipt = chain_record::read_bound::<Landing>(&state, run, owner)
            .map_err(|error| format!("handover {run}: {error}"))?
            .ok_or("handover disappeared while reading it")?;
        if receipt.common.state != "handed over"
            || !receipt.common.repository.eq_ignore_ascii_case(ctx.slug)
        {
            continue;
        }
        if record["final_head"] != receipt.detail.reviewed_head {
            // A stale handover cannot control a newer head of the same writer.
            continue;
        }
        let picked = if ctx.selection == Selection::Batches {
            chain_record::read_bound::<Pick>(&state, run, owner)
                .map_err(|error| error.to_string())?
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
        let prior = chain_record::read_bound::<LandingQueue>(&state, run, None)
            .map_err(|error| error.to_string())?;
        if rows
            .insert(
                receipt.detail.number,
                Named {
                    receipt,
                    picked,
                    prior,
                },
            )
            .is_some()
        {
            return Err("multiple writer runs name the same pull request".into());
        }
    }
    Ok(rows)
}

impl Named {
    fn head(&self) -> &str {
        &self.receipt.detail.reviewed_head
    }

    fn enabled(&self, ctx: &Ctx<'_>, handed: &Handovers) -> bool {
        ctx.act
            && ctx
                .selection
                .allows(self.receipt.detail.number, self.head(), handed)
    }

    fn now(ctx: &Ctx<'_>) -> DateTime<Utc> {
        DateTime::from_timestamp(ctx.now, 0).unwrap_or_else(Utc::now)
    }

    fn publish(
        &self,
        ctx: &Ctx<'_>,
        state: &str,
        reason: Option<&str>,
        mut detail: Landing,
    ) -> Result<(), String> {
        let mut common = self.receipt.common.clone();
        let previous = self.prior.as_ref();
        detail.since = previous
            .filter(|row| {
                row.common.state == state
                    && row.common.reason.as_deref() == reason
                    && row.detail.landing.reviewed_head == detail.reviewed_head
                    && row.detail.landing.number == detail.number
            })
            .map_or_else(|| Self::now(ctx), |row| row.detail.landing.since);
        if previous.is_some_and(|row| {
            row.common.state == state
                && row.common.reason.as_deref() == reason
                && row.detail.landing == detail
        }) {
            return Ok(());
        }
        common.time = Self::now(ctx);
        common.state = state.into();
        common.reason = reason.map(str::to_owned);
        common.attempt = previous
            .map_or(Some(1), |row| row.common.attempt.checked_add(1))
            .ok_or("landing queue attempt overflow")?;
        chain_record::write(
            &run_state(ctx),
            &Receipt {
                common,
                detail: LandingQueue { landing: detail },
            },
        )
        .map_err(|error| error.to_string())
    }

    fn row(&self, refusal: Option<&str>, queued: bool) -> Value {
        json!({"pr":self.receipt.detail.number,"head":self.head(),"act":true,
            "queued":queued,"in_queue":queued,"refusals":refusal.into_iter().collect::<Vec<_>>()})
    }

    fn refused(&self, ctx: &Ctx<'_>, reason: &str) -> Result<Value, String> {
        self.publish(ctx, "refused", Some(reason), self.receipt.detail.clone())?;
        Ok(self.row(Some(reason), false))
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
            || !repo(&pull["head"]["repo"]["full_name"])
            || pull["head"]["sha"].as_str().is_none()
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
        }
        self.publish(ctx, "queued", None, self.receipt.detail.clone())
    }

    fn merged(
        &self,
        ctx: &Ctx<'_>,
        world: &mut World<'_>,
        sources: &Sources,
        pull: &Value,
    ) -> Result<Value, String> {
        let mut detail = self.receipt.detail.clone();
        let merge = pull["merge_commit_sha"]
            .as_str()
            .ok_or("merged pull request lacks its merge commit")?;
        let at = pull["merged_at"]
            .as_str()
            .ok_or("merged pull request lacks its merge time")?;
        let group = sources
            .receipts
            .merge_group(detail.number, self.head())
            .unwrap_or(merge);
        let run =
            merge_run(world.gh, group)?.ok_or("merged pull request lacks its merge group run")?;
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
    ) -> Result<Option<Value>, String> {
        if let Some(prior) = self.prior.as_ref().filter(|row| {
            row.common.state == "merged"
                && row.detail.landing.reviewed_head == self.head()
                && row.detail.landing.number == self.receipt.detail.number
        }) {
            let mut row = self.row(None, false);
            row["merged"] = json!(true);
            row["merge_commit"] = json!(prior.detail.landing.merge_commit);
            row["merge_time"] = json!(prior.detail.landing.merge_time);
            return Ok(Some(row));
        }
        let pull = self.git_hub_pull(ctx, world.gh)?;
        if pull["head"]["sha"] != self.head() {
            return self.refused(ctx, "head-moved").map(Some);
        }
        if pull["base"]["ref"] != "main" {
            return self.refused(ctx, "base").map(Some);
        }
        if pull["merged"] == true {
            return self.merged(ctx, world, sources, &pull).map(Some);
        }
        if pull["state"] == "closed" {
            return self.refused(ctx, "closed").map(Some);
        }
        if pull["draft"] == true {
            return self.refused(ctx, "draft").map(Some);
        }
        if pull["draft"] != false {
            return Err("unreadable pull request draft state".into());
        }
        let number = self.receipt.detail.number;
        if let Some(group) = sources.queue.get(&number).cloned() {
            self.queued(ctx, sources, group.as_deref())?;
            return Ok(Some(self.row(None, true)));
        }
        if let Some(group) = sources.receipts.merge_group(number, self.head()) {
            if let Some(run) = merge_run(world.gh, group)? {
                if run["status"] == "completed" && run["conclusion"] == "failure" {
                    let id = run_id(&run)?;
                    let jobs = world.gh.pages(
                        &format!("actions/runs/{id}/jobs?per_page=100"),
                        Some("jobs"),
                    )?;
                    let tests = jobs
                        .iter()
                        .filter(|job| job["conclusion"] == "failure")
                        .filter_map(|job| job["name"].as_str())
                        .collect::<Vec<_>>();
                    let mut detail = self.receipt.detail.clone();
                    detail.merge_run_id = Some(format!("run-{id}"));
                    self.publish(ctx, "refused", Some("merge-run-red"), detail)?;
                    let mut row = self.row(Some("merge-run-red"), false);
                    row["merge_run"] = json!(id);
                    row["failed_tests"] = json!(tests);
                    return Ok(Some(row));
                }
            }
        }
        Ok(None)
    }
}

fn run_id(run: &Value) -> Result<u64, String> {
    run["id"]
        .as_u64()
        .filter(|id| *id > 0)
        .ok_or_else(|| "merge group run has no ID".into())
}

fn merge_run(gh: &mut dyn Github, group: &str) -> Result<Option<Value>, String> {
    if group.len() != 40 || !group.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("invalid merge group commit".into());
    }
    Ok(super::pace::merge_run(gh, group)?.filter(|run| run["head_sha"] == group))
}

pub(super) fn observe(
    ctx: &Ctx<'_>,
    world: &mut World<'_>,
    sources: &mut Sources,
    handed: &Handovers,
    rows: &mut Vec<Value>,
) -> BTreeSet<u64> {
    let mut observed = BTreeSet::new();
    for (&number, handover) in handed {
        if !handover.enabled(ctx, handed) {
            continue;
        }
        let answer = handover.forge_state(ctx, world, sources);
        let row = match answer {
            Ok(None) => continue,
            Ok(Some(row)) => row,
            Err(error) => {
                let mut row = handover.row(Some("unreadable"), false);
                row["detail"] = json!(crate::pull_requests::public(&error, ctx.home));
                row
            }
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
    if let Ok(queue) = &queue {
        sources.queue.clone_from(queue);
    } else {
        unread.push("merge-queue-read-back".into());
    }
    for (row, handover) in named {
        match &queue {
            Ok(_) => match handover.forge_state(ctx, world, sources) {
                Ok(Some(observed)) => {
                    *row = observed;
                    continue;
                }
                Ok(None) => {}
                Err(error) => row["detail"] = json!(crate::pull_requests::public(&error, ctx.home)),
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
