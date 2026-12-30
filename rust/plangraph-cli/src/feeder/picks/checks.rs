//! Validate the sealed pick against Keeper and repository authority.

use super::{pin_item, select, selection_deadline, Item, Pick, Prerequisites, Tick, Transport};
use crate::feeder::{form, selection, specs, Task};
use chrono::Utc;
use serde_json::Value;
use std::time::Instant;

/// Check the measured local occupancy against the trial's one-writer cap.
pub(super) fn writer_room(decision: &Value) -> Result<(), &'static str> {
    match decision["capacity"]["running_writers"].as_u64() {
        Some(0) => Ok(()),
        Some(_) => Err("trial_writer_cap"),
        None => Err("trial_writer_capacity_unavailable"),
    }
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
    inventory: &Prerequisites<'_>,
    task: &Task,
    item: &Item,
    end: Instant,
) -> Result<(), &'static str> {
    let unavailable = |_| "trial_related_ready_unavailable";
    let (project, _) = item.key.split_once(':').ok_or("item_changed")?;
    let keeper = BoundedKeeper(tick.keeper, end);
    let mut ready = form::ready_for_project(&keeper, project).map_err(unavailable)?;
    let raw_count = ready["items"].as_array().map(Vec::len);
    selection::prepare_prerequisites(&mut ready, tick.snapshot, project).map_err(unavailable)?;
    let rows = ready["items"]
        .as_array()
        .ok_or("trial_related_ready_unavailable")?;
    if raw_count != Some(rows.len()) {
        return Err("trial_related_ready_changed");
    }
    if !rows.iter().any(|row| {
        row["key"] == item.key && row["epoch"] == item.epoch && row["updated_at"] == item.revision
    }) {
        return Err("item_changed");
    }
    for row in rows {
        let prior = row["key"]
            .as_str()
            .and_then(|key| inventory.member(key))
            .ok_or("trial_related_ready_changed")?;
        if ["epoch", "updated_at", "state"]
            .iter()
            .any(|&field| row[field] != prior[field])
        {
            return Err("trial_related_ready_changed");
        }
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
    while_current(
        pick,
        || Utc::now().timestamp(),
        || compare(tick, decision, pick),
    )
}

/// Fence both ends of validation with the half-open window in the sealed record.
fn while_current(
    pick: &Pick,
    now: impl Fn() -> i64,
    validate: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let current = || {
        (pick.made..pick.valid_until)
            .contains(&now())
            .then_some(())
            .ok_or_else(|| "pick_expired".into())
    };
    current()?;
    validate()?;
    current()
}

/// Compare the named item and its proposal before producing a successful validation.
fn compare(tick: &Tick<'_>, decision: &Value, pick: &Pick) -> Result<(), String> {
    let end = selection_deadline();
    let [item] = pick.items.as_slice() else {
        return Err("trial_roster_not_singleton".into());
    };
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
        .ok_or("pick_not_proposed")?;
    writer_room(decision)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feeder::{Env, Policy};
    use pg_worker_core::run::chain_record_pick::Spec;
    use serde_json::json;
    use std::path::Path;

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
        for (edits, would_spawn, reason) in [
            (json!({"state":"claimed"}), false, "item_claimed"),
            (json!({"epoch":11}), false, "item_epoch_changed"),
            (
                json!({"updated_at":"2026-01-01T00:00:01Z"}),
                false,
                "item_revision_changed",
            ),
            (
                json!({"prerequisites_reviewed":true,"prerequisites":[{"kind":"owner_data","input_id":"fixture","owner":"fixture","resolution":null}]}),
                false,
                "prerequisites: prerequisite_unresolved",
            ),
            (json!({}), false, "no_eligible_item"),
            (json!({}), true, "pick_not_proposed"),
        ] {
            let decision = if would_spawn {
                json!({"decision":"would_spawn","reason":"eligible",
                       "would_start":[{"item_key":"demo:OTHER"}]})
            } else {
                json!({"decision":"idle","reason":"no_eligible_item"})
            };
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
        let clock = std::cell::Cell::new(now);
        assert_eq!(
            while_current(
                &pick,
                || clock.get(),
                || {
                    clock.set(pick.valid_until);
                    Ok(())
                }
            )
            .unwrap_err(),
            "pick_expired"
        );
    }
}
