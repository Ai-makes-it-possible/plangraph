//! Select one item from the ordinary dry decision and seal its dispatch inputs.

use super::{deadline::work_deadline, launch_text, selection::Prerequisites, Env};
use crate::spec::prerequisite_git::{Inventory, Source};
use chrono::DateTime;
use pg_worker_core::{
    env_check::can_execute,
    feeder::live::Setting,
    lane_repo::{self, RemoteUrls, RepoId},
    run::chain_record_pick::{Item, Pick, Spec},
};
use serde_json::{json, Value};
use std::{
    path::{Component, Path},
    time::{Duration, Instant},
};

mod spec;
mod store;
pub(super) use store::waiting;

/// The ordinary tick, as already evaluated by Keeper, policy, and local admission.
pub(super) struct Tick<'a> {
    pub env: &'a Env,
    pub repo: &'a Path,
    pub rules: &'a Path,
    pub ready: &'a Value,
    pub snapshot: &'a Value,
}

/// Require an explicit local setting with automatic starts disabled.
pub(super) fn enabled(home: &Path) -> bool {
    cfg!(target_os = "linux") && Setting::require_trial(home).is_ok()
}

/// Attempt publication independently of the ordinary tick and its exit status.
pub(super) fn observe(decision: &mut Value, state: &Path, at: i64, off: bool, tick: &Tick<'_>) {
    decision["waiting_pick"] = Value::Null;
    if let Err(reason) = store::read(state) {
        decision["pick_state_error"] = json!(reason);
        return;
    }
    if off {
        decision["trial_reason"] = json!("kill_switch");
        return;
    }
    if decision["error"] == true || decision["decision"] != "would_spawn" {
        return;
    }
    match select(tick, &decision["would_start"][0]) {
        Ok(draft) => match store::publish(state, at, |id, made, valid_until| {
            draft.pick(id, made, valid_until)
        }) {
            Ok(waiting) => decision["waiting_pick"] = waiting,
            Err(reason) => decision["pick_state_error"] = json!(reason),
        },
        Err(reason) => decision["trial_reason"] = json!(reason),
    }
}

struct Draft<'a> {
    card: &'a Value,
    reviews: &'a Path,
    item: Item,
    task: super::Task,
    wish: &'a str,
    spec: Spec,
    rules: String,
    repository: RepoId,
    addresses: RemoteUrls,
    ci: &'a str,
    landing: &'a str,
}

impl Draft<'_> {
    /// Bind the complete card and writer brief to a selection ID.
    fn pick(&self, id: String, made: i64, valid_until: i64) -> Pick {
        let directory = self.reviews.join(format!("status-{id}"));
        let status = directory.join("status.txt");
        let items = std::slice::from_ref(&self.task);
        let mut card = self.card.clone();
        card.as_object_mut()
            .expect("proposal card")
            .remove("batch_reason");
        card["writer_status_path"] = json!(status);
        card["review_dir"] = json!(directory);
        card["files"] = json!(self.task.files);
        card["item_keys"] = json!([self.item.key]);
        card["batch_id"] = json!(id);
        card["base_ref"] = json!("refs/heads/main");
        card["batch_steps"] = json!({
            "base":self.spec.commit, "batch_key":id, "repo":self.repository.path,
            "origin":self.addresses.fetch[0], "origin_urls":self.addresses,
            "writer_cap":card["writer_cap"], "ci_class_command":self.ci, "train_join_command":self.landing,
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
            wish: self.wish.into(),
            card,
            brief,
        }
    }
}

/// Select the seed of the first ordinary native proposal and resolve its immutable inputs.
fn select<'a>(tick: &Tick<'a>, proposal: &'a Value) -> Result<Draft<'a>, &'static str> {
    let card = &proposal["card"];
    if card["run_kind"] != super::WRITER_LEG
        || card["writer_cap"].as_u64().is_none_or(|cap| cap == 0)
    {
        return Err("trial_pick_ineligible");
    }
    let reviews = card["review_dir"]
        .as_str()
        .map(Path::new)
        .and_then(Path::parent)
        .ok_or("trial_pick_ineligible")?;
    let key = proposal["item_key"].as_str().ok_or("item_changed")?;
    let ready = tick.ready["items"]
        .as_array()
        .ok_or("item_changed")?
        .iter()
        .find(|row| row["key"] == key)
        .ok_or("item_changed")?;
    let inventory = Prerequisites::read(tick.snapshot).map_err(|_| "item_changed")?;
    let row = inventory.member(key).ok_or("item_changed")?;
    let item = pin_item(&inventory, row, ready)?;
    let wish = wish(row).ok_or("pick_wish_missing")?;
    let provider = |name| {
        tick.env
            .get(name)
            .filter(|command| {
                let path = Path::new(command);
                path.is_absolute()
                    && can_execute(path)
                    && pg_worker_core::redact::redact(command) == **command
            })
            .map(String::as_str)
            .ok_or("pick_batch_provider_unavailable")
    };
    let ci = provider("PLANGRAPH_BATCH_CI_CLASS_COMMAND")?;
    let landing = provider("PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND")?;
    let cap_at = Instant::now() + Duration::from_secs(5);
    let end = work_deadline().map_or(cap_at, |end| end.min(cap_at));
    let (repository, addresses) =
        lane_repo::checked_destination_before(tick.repo, "origin", Some(end), validate_origin)
            .map_err(|reason| match reason.as_str() {
                "touches_secrets" => "touches_secrets",
                "pick_origin_address_invalid" => "pick_origin_address_invalid",
                _ => "pick_repository_unavailable",
            })?;
    let source = Source {
        repo: tick.repo.into(),
        reference: "refs/remotes/origin/main".into(),
    };
    let commit = source.tip().map_err(|_| "spec_not_on_main")?;
    let tree = Inventory::read(tick.repo, &commit, end).map_err(|_| "spec_not_on_main")?;
    let spec = spec::pin(tick.repo, &tree, commit, row, ready)?;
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
    let task = super::decode_task(ready).map_err(|_| "item_changed")?;
    Ok(Draft {
        card,
        reviews,
        item,
        task,
        wish,
        spec,
        rules,
        repository,
        addresses,
        ci,
        landing,
    })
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
    if !matches!(row["state"].as_str(), Some("open" | "ready")) || ready["updated_at"] != revision {
        return Err("item_changed");
    }
    Ok(Item {
        key: row["key"].as_str().ok_or("item_changed")?.into(),
        epoch: row["epoch"].as_u64().ok_or("item_changed")?,
        revision: revision.into(),
    })
}

/// Resolve the wish named in an explicit Keeper field or metadata label.
fn wish(row: &Value) -> Option<&str> {
    row["wish"]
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
        })
        .filter(|key| {
            key.rsplit(':')
                .next()
                .is_some_and(|key| key.starts_with("WISH-"))
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b":-_.".contains(&byte))
        })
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
