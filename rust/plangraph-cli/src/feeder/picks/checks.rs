//! Validate the sealed pick against Keeper and repository authority.

use super::{select, selection_deadline, Item, Pick, Prerequisites, Tick, Transport};
use crate::feeder::{form, selection, specs, Task};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::{path::Path, time::Instant};

/// Check the named item in the snapshot even if Keeper omitted it from the ready list.
pub(super) fn pin_item<'a>(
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

struct BoundedKeeper<'a>(&'a dyn Transport, Instant);

impl Transport for BoundedKeeper<'_> {
    /// Read the normal full ready projection under the selection deadline.
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        self.0.call_before(verb, body, Some(self.1))
    }
}

/// Verify that the ordinary short-batch exception applies to the complete Keeper ready list.
pub(super) fn related_ready(
    tick: &Tick<'_>,
    task: &Task,
    item: &Item,
    end: Instant,
) -> Result<(), &'static str> {
    let unavailable = |_| "trial_related_ready_unavailable";
    let (project, _) = item.key.split_once(':').ok_or("item_changed")?;
    let keeper = BoundedKeeper(tick.keeper, end);
    let mut ready = form::ready_for_project(&keeper, project).map_err(unavailable)?;
    selection::prepare_prerequisites(&mut ready, tick.snapshot, project).map_err(unavailable)?;
    let rows = ready["items"]
        .as_array()
        .ok_or("trial_related_ready_unavailable")?;
    if !rows.iter().any(|row| {
        row["key"] == item.key && row["epoch"] == item.epoch && row["updated_at"] == item.revision
    }) {
        return Err("item_changed");
    }
    for row in rows {
        selection::decode_task(row).map_err(unavailable)?;
    }
    let eligible = selection::eligible(&ready, &[]).ok_or("trial_related_ready_unavailable")?;
    for mut other in eligible.into_iter().filter(|other| other.key != item.key) {
        if Instant::now() >= end {
            return Err("tick_budget");
        }
        if let Some(files) = specs::write_set(tick.repo, &other.key).map_err(unavailable)? {
            other.files = files;
        }
        if selection::related(&other, std::slice::from_ref(task)) {
            return Err("trial_related_ready_item");
        }
    }
    Ok(())
}

/// Revalidate the named proposal against current dry admission and compare every sealed input.
#[allow(
    dead_code,
    reason = "The named dispatch caller belongs to the next cut"
)]
pub(in crate::feeder) fn rebuild(
    tick: &Tick<'_>,
    decision: &Value,
    pick: &Pick,
) -> Result<(), String> {
    let end = selection_deadline();
    let [item] = pick.items.as_slice() else {
        return Err("trial_roster_not_singleton".into());
    };
    if !(pick.made..pick.valid_until).contains(&Utc::now().timestamp()) {
        return Err("pick_expired".into());
    }
    let inventory = Prerequisites::read(tick.snapshot)?;
    let (_, current) = pin_item(&inventory, &item.key).map_err(|reason| {
        if reason == "waits_for_owner" {
            if let Some(hold) = inventory
                .member(&item.key)
                .and_then(|row| inventory.parked(row).into_iter().next())
            {
                return format!(
                    "prerequisites: {}",
                    hold["reason"].as_str().unwrap_or("unavailable")
                );
            }
        }
        reason.into()
    })?;
    if current.epoch != item.epoch {
        return Err("item_epoch_changed".into());
    }
    if current.revision != item.revision {
        return Err("item_revision_changed".into());
    }
    let refused = || {
        pg_worker_core::redact::redact(decision["reason"].as_str().unwrap_or("pick_not_startable"))
    };
    if decision["error"] == true || decision["decision"] != "would_spawn" {
        return Err(refused());
    }
    let proposal = decision["would_start"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|proposal| {
            proposal["item_key"] == item.key
                || proposal["item_keys"]
                    .as_array()
                    .is_some_and(|keys| keys.iter().any(|key| key == &item.key))
        })
        .ok_or_else(refused)?;
    let live =
        select(tick, &inventory, proposal, end)?.pick(pick.id.clone(), pick.made, pick.valid_until);
    let changed: Vec<_> = [
        (pick.items != live.items, "items"),
        (pick.spec != live.spec, "spec revision"),
        (pick.wish != live.wish, "wish"),
        (pick.card != live.card, "card"),
        (pick.brief != live.brief, "brief"),
    ]
    .into_iter()
    .filter_map(|(differs, field)| differs.then_some(field))
    .collect();
    if !changed.is_empty() {
        return Err(format!("pick inputs changed: {}", changed.join(", ")));
    }
    Ok(())
}

/// Permit Git's conventional SSH user while refusing credentials in every effective address.
pub(super) fn validate_origin(address: &str) -> Result<(), &'static str> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feeder::{Env, Policy};
    use pg_worker_core::run::chain_record_pick::Spec;
    use serde_json::json;

    struct NoReads;

    impl Transport for NoReads {
        /// Named item holds are decided from the supplied snapshot alone.
        fn call(&self, _: &str, _: Option<Value>) -> Result<Value, String> {
            panic!("an item hold must precede provider reads")
        }
    }

    /// Keep claim, prerequisite, and revision holds visible when there is no dry proposal.
    #[test]
    fn rebuild_reports_the_named_item_before_the_scheduler() {
        let key = "demo:ONE";
        let revision = "2026-01-01T00:00:00Z";
        let now = Utc::now().timestamp();
        let pick = Pick {
            id: "run-fixture".into(),
            items: vec![Item {
                key: key.into(),
                epoch: 10,
                revision: revision.into(),
            }],
            spec: Spec {
                path: String::new(),
                digest: String::new(),
                commit: String::new(),
            },
            made: now,
            valid_until: now + 60,
            wish: "demo:WISH-FIXTURE".into(),
            card: json!({}),
            brief: String::new(),
        };
        let ready = json!({"items":[]});
        let decision = json!({"decision":"idle","reason":"no_eligible_item"});
        for (edits, reason) in [
            (json!({"state":"claimed"}), "item_claimed"),
            (json!({"epoch":11}), "item_epoch_changed"),
            (
                json!({"updated_at":"2026-01-01T00:00:01Z"}),
                "item_revision_changed",
            ),
            (
                json!({"prerequisites_reviewed":true,"prerequisites":[{"kind":"owner_data","input_id":"fixture","owner":"fixture","resolution":null}]}),
                "prerequisites: prerequisite_unresolved",
            ),
            (json!({}), "no_eligible_item"),
        ] {
            let mut item = json!({"key":key,"state":"open","epoch":10,"updated_at":revision});
            item.as_object_mut()
                .unwrap()
                .extend(edits.as_object().unwrap().clone());
            let snapshot = json!({"items":[item]});
            let tick = Tick {
                env: &Env::new(),
                repo: Path::new("."),
                rules: Path::new("rules.md"),
                ready: &ready,
                snapshot: &snapshot,
                policy: &Policy::default(),
                keeper: &NoReads,
            };
            assert_eq!(rebuild(&tick, &decision, &pick).unwrap_err(), reason);
        }
    }
}
