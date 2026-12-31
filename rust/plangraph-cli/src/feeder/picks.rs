//! Select one item from the ordinary dry decision and seal its dispatch inputs.

use super::{
    deadline::work_deadline, launch_text, live::Setting, selection::Prerequisites, Env, Policy,
    Transport,
};
use crate::spec::prerequisite_git::{Inventory, Source};
use chrono::{DateTime, Utc};
use pg_worker_core::{
    env_check::can_execute,
    lane_repo::{self, RemoteUrls, RepoId},
    run::{
        chain_record_pick::{Item, Pick, Spec},
        record::valid_item_key,
    },
};
use serde_json::{json, Value};
use std::{
    path::{Component, Path},
    time::{Duration, Instant},
};

pub(in crate::feeder) mod checks;
mod pin;
mod spec;
pub(in crate::feeder) mod store;
use pin::{pin_item, validate_origin, wish};
pub(super) use store::waiting;

/// The ordinary tick, as already evaluated by Keeper, policy, and local admission.
pub(super) struct Tick<'a> {
    pub env: &'a Env,
    pub repo: &'a Path,
    pub rules: &'a Path,
    pub ready: &'a Value,
    pub snapshot: &'a Value,
    pub policy: &'a Policy,
    pub keeper: &'a dyn Transport,
}

/// Require an explicit local setting with automatic starts disabled.
pub(super) fn enabled(home: &Path) -> bool {
    cfg!(target_os = "linux") && Setting::require_trial(home).is_ok()
}

/// Attempt publication independently of the ordinary tick and its exit status.
pub(super) fn observe(
    decision: &mut Value,
    home: &Path,
    state: &Path,
    observed: DateTime<Utc>,
    clock: fn() -> i64,
    tick: Option<&Tick<'_>>,
) {
    decision["waiting_pick"] = Value::Null;
    let reason =
        pg_worker_core::redact::redact(decision["reason"].as_str().unwrap_or("trial_no_selection"));
    let selection = match tick {
        _ if pg_worker_core::host_launch::feeder_off(home) => Err("kill_switch"),
        Some(tick) if decision["error"] != true && decision["decision"] == "would_spawn" => {
            first_pick(tick, decision)
        }
        _ => Err(reason.as_str()),
    };
    let publish = store::publish(
        state,
        observed,
        clock,
        selection.map(|draft| move |id, made, until| draft.pick(id, made, until)),
        || Setting::require_trial(home).map(|()| pg_worker_core::host_launch::feeder_off(home)),
    );
    match publish {
        Ok(waiting) => waiting.show(decision),
        Err(reason) => decision["pick_state_error"] = json!(reason),
    };
}

struct Draft<'a> {
    reviews: &'a Path,
    repo: &'a Path,
    policy: &'a Policy,
    host: &'a str,
    cap: u64,
    items: Vec<Item>,
    tasks: Vec<super::Task>,
    wish: String,
    spec: Spec,
    rules: String,
    repository: RepoId,
    addresses: RemoteUrls,
    ci_class_command: String,
    train_join_command: String,
}

impl Draft<'_> {
    /// Bind the complete card and writer brief to a selection ID.
    fn pick(&self, id: String, made: i64, valid_until: i64) -> Pick {
        let directory = self.reviews.join(format!("status-{id}"));
        let status = directory.join("status.txt");
        let items = self.tasks.as_slice();
        let mut card = launch_text::batch_card(
            items,
            &self.repo.to_string_lossy(),
            &self.reviews.to_string_lossy(),
            &status.to_string_lossy(),
            self.policy,
            self.host,
        );
        card["writer_cap"] = json!(self.cap);
        card["item_keys"] = json!(self.items.iter().map(|item| &item.key).collect::<Vec<_>>());
        card["batch_id"] = json!(id);
        card["base_ref"] = json!("refs/heads/main");
        // Batch admission re-reads the Keeper and refuses a lone item if a related one is ready.
        if self.items.len() == 1 {
            card["batch_reason"] = json!("no-related-ready-item");
        }
        card["batch_steps"] = json!({
            "base":self.spec.commit, "batch_key":id, "repo":self.repository.path,
            "origin":self.addresses.fetch[0], "origin_urls":self.addresses,
            "writer_cap":card["writer_cap"],
        });
        card["batch_steps"]["ci_class_command"] = json!(self.ci_class_command);
        card["batch_steps"]["train_join_command"] = json!(self.train_join_command);
        let trailer = launch_text::native_trailer(&card);
        let rules = self.rules.replace("{{writer_trailer}}", &trailer);
        let brief = launch_text::native_batch_brief(
            items,
            &rules,
            &status.to_string_lossy(),
            &trailer,
            &super::writer_order::Writer::native().family,
            &self.spec.commit,
        );
        Pick {
            id,
            items: self.items.clone(),
            spec: self.spec.clone(),
            made,
            valid_until,
            wish: self.wish.clone(),
            card,
            brief,
        }
    }
}

const CI_COMMAND: &str = "PLANGRAPH_BATCH_CI_CLASS_COMMAND";
const LANDING_COMMAND: &str = "PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND";

/// A provider the native batch runner can run: absolute, executable and free of redaction.
fn provider<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
    env.get(name)
        .filter(|command| {
            let path = Path::new(command);
            path.is_absolute()
                && can_execute(path)
                && pg_worker_core::redact::redact(command) == **command
        })
        .map(String::as_str)
}

/// Check each admitted proposal in order, as a whole roster, without changing the ordinary decision.
fn first_pick<'a>(tick: &Tick<'a>, decision: &'a Value) -> Result<Draft<'a>, &'static str> {
    let mut first_hold = None;
    for proposal in decision["would_start"].as_array().into_iter().flatten() {
        if work_deadline().is_some_and(|end| Instant::now() >= end) {
            return Err("tick_budget");
        }
        match select(tick, proposal, &decision["host"]) {
            Ok(draft) => return Ok(draft),
            Err(reason) => {
                first_hold.get_or_insert(reason);
            }
        }
    }
    Err(first_hold.unwrap_or("trial_no_selection"))
}

/// The keys of a proposal's roster, in proposal order and without repeats.
fn roster_keys(proposal: &Value) -> Result<Vec<&str>, &'static str> {
    let keys = match proposal["item_keys"].as_array() {
        Some(keys) => keys.iter().map(Value::as_str).collect::<Vec<_>>(),
        None => vec![proposal["item_key"].as_str()],
    };
    let keys = keys
        .into_iter()
        .map(|key| key.filter(|key| valid_item_key(key)).ok_or("item_changed"))
        .collect::<Result<Vec<_>, _>>()?;
    let distinct = keys.iter().collect::<std::collections::BTreeSet<_>>().len();
    if keys.is_empty() || keys.len() > super::batch_admission::MAX_ITEMS || distinct != keys.len() {
        return Err("trial_pick_ineligible");
    }
    Ok(keys)
}

/// What one roster member pins before the shared repository checks.
struct Member {
    item: Item,
    task: super::Task,
    wish: String,
    row: Value,
}

/// Resolve the live item, wish and task of one roster member against the ready inventory.
fn member(
    tick: &Tick<'_>,
    inventory: &Prerequisites<'_>,
    key: &str,
) -> Result<Member, &'static str> {
    let ready = tick.ready["items"]
        .as_array()
        .ok_or("item_changed")?
        .iter()
        .find(|row| row["key"] == key)
        .ok_or("item_changed")?;
    let row = inventory.member(key).ok_or("item_changed")?;
    let item = pin_item(inventory, row, ready)?;
    let wish = wish(inventory, row).ok_or("pick_wish_missing")?;
    let mut task = super::decode_task(row).map_err(|_| "item_changed")?;
    let admitted = super::decode_task(ready).map_err(|_| "item_changed")?;
    task.files = admitted.files.clone();
    if super::brief(&task, "") != super::brief(&admitted, "")
        || row["review_tier"] != ready["review_tier"]
    {
        return Err("item_changed");
    }
    Ok(Member {
        item,
        task,
        wish,
        row: row.clone(),
    })
}

/// Resolve the immutable inputs of every item in an ordinary native proposal.
fn select<'a>(
    tick: &Tick<'a>,
    proposal: &'a Value,
    host: &'a Value,
) -> Result<Draft<'a>, &'static str> {
    let card = &proposal["card"];
    if card["run_kind"] != super::WRITER_LEG {
        return Err("trial_pick_ineligible");
    }
    let cap = card["writer_cap"]
        .as_u64()
        .filter(|&cap| cap > 0)
        .ok_or("trial_pick_ineligible")?;
    let reviews = card["review_dir"]
        .as_str()
        .map(Path::new)
        .and_then(Path::parent)
        .ok_or("trial_pick_ineligible")?;
    let inventory = Prerequisites::read(tick.snapshot).map_err(|_| "item_changed")?;
    let members = roster_keys(proposal)?
        .into_iter()
        .map(|key| member(tick, &inventory, key))
        .collect::<Result<Vec<_>, _>>()?;
    let [ci_class_command, train_join_command] = [CI_COMMAND, LANDING_COMMAND].map(|name| {
        provider(tick.env, name)
            .map(str::to_owned)
            .ok_or("pick_batch_provider_unavailable")
    });
    let (ci_class_command, train_join_command) = (ci_class_command?, train_join_command?);
    let cap_at = Instant::now() + Duration::from_secs(5);
    let end = work_deadline().map_or(cap_at, |end| end.min(cap_at));
    let (repository, addresses) =
        lane_repo::checked_destination_before(tick.repo, "origin", Some(end), validate_origin)
            .map_err(|reason| match reason.as_str() {
                "touches_secrets" => "touches_secrets",
                "pick_origin_address_invalid" => "pick_origin_address_invalid",
                _ => "pick_repository_unavailable",
            })?;
    lane_repo::check_batch_origin(
        &repository,
        &repository.path,
        &addresses.fetch[0],
        Some(&addresses.fetch[0]),
        tick.env.get("GH_REPO").map(String::as_str),
        tick.env.get("GH_HOST").map(String::as_str),
    )
    .map_err(|_| "pick_repository_ineligible")?;
    let mut packet = None;
    for member in &members {
        let landed = spec_for_item(
            tick.repo,
            tick.keeper,
            &member.row,
            Some(&member.task.files),
            end,
        )?;
        packet.get_or_insert(landed);
    }
    let (tree, spec) = packet.ok_or("trial_pick_ineligible")?;
    let wish = members[0].wish.clone();
    let rules = if tick.rules.is_absolute() {
        tick.rules
            .strip_prefix(tick.repo)
            .map_err(|_| "house_rules_not_on_main")?
    } else {
        tick.rules
    };
    if !rules
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err("house_rules_not_on_main");
    }
    let rules = tree.file(rules).map_err(|_| "house_rules_not_on_main")?;
    Ok(Draft {
        reviews,
        repo: tick.repo,
        policy: tick.policy,
        host: host.as_str().ok_or("trial_pick_ineligible")?,
        cap,
        items: members.iter().map(|member| member.item.clone()).collect(),
        tasks: members.into_iter().map(|member| member.task).collect(),
        wish,
        spec,
        rules,
        repository,
        addresses,
        ci_class_command,
        train_join_command,
    })
}

/// Verify the live item risk and all three blobs of its landed spec packet.
fn spec_for_item(
    repo: &Path,
    keeper: &dyn Transport,
    row: &Value,
    files: Option<&[String]>,
    end: Instant,
) -> Result<(Inventory, Spec), &'static str> {
    let key = row["key"].as_str().ok_or("item_changed")?;
    let key_query: String = url::form_urlencoded::byte_serialize(key.as_bytes()).collect();
    let keeper_card = keeper
        .call_before(
            &format!("show?fmt=json&pick_card=1&key={key_query}"),
            None,
            Some(end),
        )
        .map_err(|error| {
            if error == "item_card_missing" {
                "item_card_missing"
            } else {
                "item_risk_unreadable"
            }
        })?;
    let risk_tags = keeper_card["risk_tags"]
        .as_array()
        .filter(|_| keeper_card["key"] == key)
        .ok_or("item_risk_unreadable")?;
    let source = Source {
        repo: repo.into(),
        reference: "refs/remotes/origin/main".into(),
    };
    let commit = source.tip().map_err(|_| "spec_not_on_main")?;
    let tree = Inventory::read(repo, &commit, end).map_err(|_| "spec_not_on_main")?;
    let spec = spec::pin(repo, &tree, commit, row, files, risk_tags)?;
    Ok((tree, spec))
}
