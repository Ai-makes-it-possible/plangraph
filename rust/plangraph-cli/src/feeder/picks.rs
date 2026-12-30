//! Seal an eligible singleton from the ordinary dry decision.

use super::{
    deadline::work_deadline, launch_text, live::Setting, selection::Prerequisites, Env, Policy,
    Transport,
};
use chrono::{DateTime, Utc};
use pg_worker_core::{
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

pub(super) mod checks;
mod spec;
mod store;
pub(super) use store::waiting;

const SINGLETON_REASON: &str = "no-related-ready-item";
const TRIAL_FORMAT: u64 = 1;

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
    let mut skipped = Vec::new();
    let selection = match tick {
        _ if pg_worker_core::host_launch::feeder_off(home) => Err("kill_switch"),
        Some(tick) if decision["error"] != true && decision["decision"] == "would_spawn" => {
            first_pick(tick, decision, &mut skipped)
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
    if !skipped.is_empty() {
        decision["trial_skipped"] = json!(skipped);
    }
    match publish {
        Ok(waiting) => waiting.show(decision),
        Err(reason) => decision["pick_state_error"] = json!(reason),
    };
}

struct Draft<'a> {
    reviews: &'a Path,
    admitted_card: &'a Value,
    item: Item,
    task: super::Task,
    wish: String,
    spec: Spec,
    rules: String,
    repository: RepoId,
    addresses: RemoteUrls,
}

impl Draft<'_> {
    /// Bind the complete card and writer brief to a selection ID.
    fn pick(&self, id: String, made: i64, valid_until: i64) -> Pick {
        let directory = self.reviews.join(format!("status-{id}"));
        let status = directory.join("status.txt");
        let items = std::slice::from_ref(&self.task);
        let mut card = self.admitted_card.clone();
        card["review_dir"] = json!(directory);
        card["writer_status_path"] = json!(status);
        card["writer_cap"] = json!(1);
        card["item_keys"] = json!([self.item.key]);
        card["batch_reason"] = json!(SINGLETON_REASON);
        card["batch_id"] = json!(id);
        card["base_ref"] = json!("refs/heads/main");
        card["batch_steps"] = json!({
            "base":self.spec.commit, "batch_key":id, "repo":self.repository.path,
            "origin":self.addresses.fetch[0], "origin_urls":self.addresses,
            "writer_cap":card["writer_cap"], "trial_format":TRIAL_FORMAT,
        });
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

/// Bound all proposal validation by one read window and the ordinary tick deadline.
fn selection_deadline() -> Instant {
    let cap = Instant::now() + Duration::from_secs(5);
    work_deadline().map_or(cap, |end| end.min(cap))
}

/// Take the first eligible proposal, retaining the reasons earlier proposals were held.
fn first_pick<'a>(
    tick: &Tick<'a>,
    decision: &'a Value,
    skipped: &mut Vec<Value>,
) -> Result<Draft<'a>, &'static str> {
    checks::writer_room(decision)?;
    let end = selection_deadline();
    let inventory = Prerequisites::read(tick.snapshot).map_err(|_| "item_changed")?;
    let mut first_hold = None;
    for proposal in decision["would_start"].as_array().into_iter().flatten() {
        if Instant::now() >= end {
            return Err("tick_budget");
        }
        match select(tick, &inventory, proposal, end) {
            Ok(draft) => return Ok(draft),
            Err(reason) => {
                first_hold.get_or_insert(reason);
                skipped.push(json!({"item_keys":proposal["item_keys"],"reason":reason}));
            }
        }
    }
    Err(first_hold.unwrap_or("trial_no_selection"))
}

/// Bind the immutable inputs of one complete ordinary native proposal.
fn select<'a>(
    tick: &Tick<'a>,
    inventory: &Prerequisites<'_>,
    proposal: &'a Value,
    end: Instant,
) -> Result<Draft<'a>, &'static str> {
    let card = &proposal["card"];
    if card["run_kind"] != super::WRITER_LEG
        || card["writer_cap"].as_u64().is_none_or(|cap| cap == 0)
        || card["estimate_tokens"] != tick.policy.estimate_tokens
        || card["repo"].as_str() != tick.repo.to_str()
        || card["model"].as_str().is_none()
        || card["effort"].as_str().is_none()
    {
        return Err("trial_pick_ineligible");
    }
    let Some([key]) = proposal["item_keys"].as_array().map(Vec::as_slice) else {
        return Err("trial_roster_not_singleton");
    };
    if proposal["item_key"] != *key
        || card["item_key"] != *key
        || card
            .get("item_keys")
            .is_some_and(|keys| keys != &proposal["item_keys"])
        || card.get("batch_exception").is_some()
        || card
            .get("batch_reason")
            .is_some_and(|reason| reason != SINGLETON_REASON)
    {
        return Err("trial_roster_not_singleton");
    }
    let key = key
        .as_str()
        .filter(|key| valid_item_key(key))
        .ok_or("item_changed")?;
    let (row, item) = pin_item(inventory, key)?;
    let reviews = card["review_dir"]
        .as_str()
        .map(Path::new)
        .and_then(Path::parent)
        .ok_or("trial_pick_ineligible")?;
    let ready = tick.ready["items"]
        .as_array()
        .ok_or("item_changed")?
        .iter()
        .find(|row| row["key"] == key)
        .ok_or("item_changed")?;
    if ready["updated_at"] != item.revision || ready["epoch"] != item.epoch {
        return Err("item_changed");
    }
    let wish = wish(inventory, row).ok_or("pick_wish_missing")?;
    let mut task = super::decode_task(row).map_err(|_| "item_changed")?;
    let admitted = super::decode_task(ready).map_err(|_| "item_changed")?;
    task.files = admitted.files.clone();
    if super::brief(&task, "") != super::brief(&admitted, "")
        || row["review_tier"] != ready["review_tier"]
        || card["files"] != json!(admitted.files)
    {
        return Err("item_changed");
    }
    let (tree, spec) = spec::for_item(tick, row, &task.files, end)?;
    checks::related_ready(tick, inventory, &task, &item, end)?;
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
    if Instant::now() >= end {
        return Err("tick_budget");
    }
    Ok(Draft {
        reviews,
        admitted_card: card,
        item,
        task,
        wish,
        spec,
        rules,
        repository,
        addresses,
    })
}

/// Check the named item in the snapshot even if Keeper omitted it from the ready list.
fn pin_item<'a>(
    inventory: &Prerequisites<'a>,
    key: &str,
) -> Result<(&'a Value, Item), &'static str> {
    let row = inventory.member(key).ok_or("item_changed")?;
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
        || !inventory.parked(row).is_empty()
    {
        return Err("waits_for_owner");
    }
    if !matches!(row["state"].as_str(), Some("open" | "ready")) {
        return Err("item_changed");
    }
    let revision = row["updated_at"]
        .as_str()
        .filter(|rev| DateTime::parse_from_rfc3339(rev).is_ok())
        .ok_or("item_changed")?;
    Ok((
        row,
        Item {
            key: key.into(),
            epoch: row["epoch"].as_u64().ok_or("item_changed")?,
            revision: revision.into(),
        },
    ))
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

/// Permit Git's conventional SSH user while refusing credentials in every effective address.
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
        let authority = rest.split('/').next().unwrap_or_default();
        let authority = if url.scheme() == "ssh" && url.username() == "git" {
            authority.strip_prefix("git@").unwrap_or(authority)
        } else {
            authority
        };
        if authority.contains('@')
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("touches_secrets");
        }
        if !matches!(url.scheme(), "https" | "http" | "ssh" | "git" | "file") {
            return Err("pick_origin_address_invalid");
        }
    } else if let Some((authority, path)) = address
        .split_once(':')
        .filter(|(authority, _)| !authority.contains(['/', '\\']))
    {
        if authority
            .strip_prefix("git@")
            .unwrap_or(authority)
            .contains('@')
            || path.contains(['?', '#'])
        {
            return Err("touches_secrets");
        }
        if path.starts_with(':') {
            return Err("pick_origin_address_invalid");
        }
    }
    Ok(())
}
