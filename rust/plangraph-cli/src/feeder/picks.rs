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
mod spec;
pub(in crate::feeder) mod store;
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
    item: Item,
    task: super::Task,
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
        let items = std::slice::from_ref(&self.task);
        let mut card = launch_text::batch_card(
            items,
            &self.repo.to_string_lossy(),
            &self.reviews.to_string_lossy(),
            &status.to_string_lossy(),
            self.policy,
            self.host,
        );
        card["writer_cap"] = json!(self.cap);
        card["item_keys"] = json!([self.item.key]);
        card["batch_id"] = json!(id);
        card["base_ref"] = json!("refs/heads/main");
        // Batch admission re-reads the Keeper and refuses the pick if a related item is ready.
        card["batch_reason"] = json!("no-related-ready-item");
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
            items: vec![self.item.clone()],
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

/// Check the seed item of each admitted proposal in order without changing the ordinary decision.
fn first_pick<'a>(tick: &Tick<'a>, decision: &'a Value) -> Result<Draft<'a>, &'static str> {
    let mut first_hold = None;
    for proposal in decision["would_start"].as_array().into_iter().flatten() {
        if work_deadline().is_some_and(|end| Instant::now() >= end) {
            return Err("tick_budget");
        }
        // A related set goes out whole; a pick of its seed alone would never pass batch admission.
        if proposal["item_keys"]
            .as_array()
            .is_some_and(|keys| keys.len() != 1)
        {
            first_hold.get_or_insert("pick_roster_not_single");
            continue;
        }
        match select(tick, proposal, &proposal["item_key"], &decision["host"]) {
            Ok(draft) => return Ok(draft),
            Err(reason) => {
                first_hold.get_or_insert(reason);
            }
        }
    }
    Err(first_hold.unwrap_or("trial_no_selection"))
}

/// Resolve the immutable inputs of one item in an ordinary native proposal.
fn select<'a>(
    tick: &Tick<'a>,
    proposal: &'a Value,
    key: &Value,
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
    let key = key
        .as_str()
        .filter(|key| valid_item_key(key))
        .ok_or("item_changed")?;
    let ready = tick.ready["items"]
        .as_array()
        .ok_or("item_changed")?
        .iter()
        .find(|row| row["key"] == key)
        .ok_or("item_changed")?;
    let inventory = Prerequisites::read(tick.snapshot).map_err(|_| "item_changed")?;
    let row = inventory.member(key).ok_or("item_changed")?;
    let item = pin_item(&inventory, row, ready)?;
    let wish = wish(&inventory, row).ok_or("pick_wish_missing")?;
    let mut task = super::decode_task(row).map_err(|_| "item_changed")?;
    let admitted = super::decode_task(ready).map_err(|_| "item_changed")?;
    task.files = admitted.files.clone();
    if super::brief(&task, "") != super::brief(&admitted, "")
        || row["review_tier"] != ready["review_tier"]
    {
        return Err("item_changed");
    }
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
    let (tree, spec) = spec_for_item(tick.repo, tick.keeper, row, &task.files, end)?;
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
        item,
        task,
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
    files: &[String],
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

/// Require the authoritative open item and matching ready revision.
fn pin_item(
    snapshot: &Prerequisites<'_>,
    row: &Value,
    ready: &Value,
) -> Result<Item, &'static str> {
    if matches!(
        row["state"].as_str(),
        Some("claimed" | "running" | "in_review")
    ) || row["claimed_by"]
        .as_str()
        .is_some_and(|name| !name.is_empty())
    {
        return Err("item_claimed");
    }
    if row["operator"] == true
        || row["operator"] == 1
        || row["waits_on_operator"] == true
        || !snapshot.parked(row).is_empty()
    {
        return Err("waits_for_owner");
    }
    let revision = row["updated_at"]
        .as_str()
        .filter(|rev| DateTime::parse_from_rfc3339(rev).is_ok())
        .ok_or("item_changed")?;
    if !matches!(row["state"].as_str(), Some("open" | "ready"))
        || ready["updated_at"] != revision
        || ready["epoch"] != row["epoch"]
    {
        return Err("item_changed");
    }
    Ok(Item {
        key: row["key"].as_str().ok_or("item_changed")?.into(),
        epoch: row["epoch"].as_u64().ok_or("item_changed")?,
        revision: revision.into(),
    })
}

/// Resolve the explicit link through the Keeper's owner-wish register.
fn wish(inventory: &Prerequisites<'_>, row: &Value) -> Option<String> {
    let key = row["wish"]
        .as_str()
        .or_else(|| row["serves"].as_str())
        .or_else(|| {
            ["note", "description"].into_iter().find_map(|field| {
                row[field].as_str()?.lines().find_map(|line| {
                    let (name, value) = line.trim_start_matches([' ', '-']).split_once(": ")?;
                    matches!(name.to_ascii_lowercase().as_str(), "wish" | "serves")
                        .then_some(value.trim().trim_matches(['"', '`']))
                })
            })
        })?;
    let key = if key.contains(':') {
        key.to_owned()
    } else {
        format!("{}:{key}", row["project"].as_str()?)
    };
    let refs = inventory.member("plangraph:OWNER-WISHES")?["depends_on"].as_array()?;
    (refs.iter().any(|entry| entry == &key) && inventory.member(&key).is_some()).then_some(key)
}

/// Refuse login data before accepting any effective fetch or push address.
fn validate_origin(address: &str) -> Result<(), &'static str> {
    if address.chars().any(char::is_control) {
        return Err("pick_origin_address_invalid");
    }
    if Path::new(address).is_absolute()
        || matches!(
            address.as_bytes(),
            [b'A'..=b'Z' | b'a'..=b'z', b':', b'/' | b'\\', ..]
        )
    {
        return Ok(());
    }
    if let Some((_, rest)) = address.split_once("://") {
        let url = url::Url::parse(address).map_err(|_| "pick_origin_address_invalid")?;
        if rest
            .split('/')
            .next()
            .is_some_and(|authority| authority.contains('@'))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("touches_secrets");
        }
    } else if address
        .split_once(':')
        .is_some_and(|(authority, _)| !authority.contains(['/', '\\']) && authority.contains('@'))
    {
        return Err("touches_secrets");
    }
    Ok(())
}
