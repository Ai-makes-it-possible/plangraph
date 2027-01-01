//! Compare the immutable selection with the inputs of a hand start.

use super::*;
use crate::feeder::adapters::Keeper;
use pg_worker_core::run::{
    chain_record::{Admission, Receipt},
    chain_record_pick::{booking::Booking, content_digest},
};

/// The live roster of a pick and the fingerprint of each member, in pick order.
pub(in crate::feeder) struct Rebuilt {
    pub items: Vec<Item>,
    pub definitions: Vec<String>,
}

/// Report each changed field without showing either value in a refusal.
fn differences(path: &str, old: &Value, new: &Value, fields: &mut Vec<String>) {
    if let (Some(old), Some(new)) = (old.as_object(), new.as_object()) {
        let keys: std::collections::BTreeSet<_> = old.keys().chain(new.keys()).collect();
        for key in keys {
            let field = format!("{path}.{key}");
            match (old.get(key), new.get(key)) {
                (Some(old), Some(new)) => differences(&field, old, new, fields),
                _ => fields.push(field),
            }
        }
    } else if old != new {
        fields.push(path.into());
    }
}

/// Reconstruct the live card from the same admission code that formed the pick.
pub(in crate::feeder) fn rebuild(
    tick: &Tick<'_>,
    row: &Value,
    pick: &Pick,
) -> Result<Rebuilt, String> {
    let refused = |reason: &str| match reason {
        "trial_pick_ineligible" => "card.run_kind or card.writer_cap changed".into(),
        "touches_secrets" | "pick_repository_unavailable" | "pick_origin_address_invalid" => {
            format!("card.batch_steps.origin_urls: {reason}")
        }
        "pick_repository_ineligible" => format!("card.batch_steps.repo: {reason}"),
        "spec_not_on_main" | "spec_packet_invalid" => format!("spec revision: {reason}"),
        reason => reason.into(),
    };
    let steps = &pick.card["batch_steps"];
    for (field, variable) in [
        ("ci_class_command", "PLANGRAPH_BATCH_CI_CLASS_COMMAND"),
        ("train_join_command", "PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND"),
    ] {
        if tick
            .env
            .get(variable)
            .is_none_or(|command| json!(command) != steps[field])
        {
            return Err(format!("card.batch_steps.{field} changed or unavailable"));
        }
    }
    let proposal = &row["would_start"][0];
    if row["error"] == true || proposal.is_null() {
        // A member another run took is named, not reported as an empty proposal.
        if Prerequisites::read(tick.snapshot).is_ok_and(|inventory| {
            pick.items
                .iter()
                .any(|item| inventory.member(&item.key).is_some_and(taken))
        }) {
            return Err("item_claimed".into());
        }
        return Err(row["reason"]
            .as_str()
            .unwrap_or("pick_not_startable")
            .into());
    }
    let draft = select(tick, proposal, &row["host"]).map_err(refused)?;
    let live = draft.pick(pick.id.clone(), pick.made, pick.valid_until);
    let mut fields = Vec::new();
    differences("card", &pick.card, &live.card, &mut fields);
    if pick.spec != live.spec {
        fields.push("spec revision".into());
    }
    if pick.brief != live.brief {
        fields.push("brief".into());
    }
    if pick.wish != live.wish {
        fields.push("wish".into());
    }
    if !fields.is_empty() {
        return Err(format!("pick inputs changed: {}", fields.join(", ")));
    }
    let inventory = Prerequisites::read(tick.snapshot)?;
    let definitions = draft
        .items
        .iter()
        .map(|item| {
            inventory
                .member(&item.key)
                .map(definition)
                .ok_or("item_revision_unavailable")
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Rebuilt {
        items: draft.items,
        definitions,
    })
}

/// Whether the item is no longer open or ready, or carries a claimant.
fn taken(row: &Value) -> bool {
    !matches!(row["state"].as_str(), Some("open" | "ready"))
        || row["claimed_by"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
}

/// Fingerprint the item fields that a claim and release do not change.
fn definition(row: &Value) -> String {
    let mut contents = row.clone();
    if let Some(fields) = contents.as_object_mut() {
        for field in [
            "state",
            "epoch",
            "updated_at",
            "claimed_by",
            "delegate",
            "lease_until",
            "reviewer",
            "review_waiver",
            "round",
            "worker_run",
            "reviewer_run",
            "run_ids",
            "exec_run_id",
            "writer_model",
            "seat_models",
            "effective_priority",
            "priority_via",
        ] {
            fields.remove(field);
        }
    }
    content_digest(contents)
}

/// Check trial controls after longer reads and immediately before allowing a start.
pub(in crate::feeder) fn controls(home: &Path, pick: &Pick) -> Result<(), String> {
    Setting::require_trial(home)?;
    if pg_worker_core::host_launch::feeder_off(home) {
        return Err("kill_switch".into());
    }
    if !(pick.made..pick.valid_until).contains(&Utc::now().timestamp()) {
        return Err("pick_expired".into());
    }
    Ok(())
}

/// Validate the pre-claim roster or the newly acquired epochs against the same booking.
fn item_check(
    booking: &Booking,
    snapshot: &Value,
    admission: Option<&Receipt<Admission>>,
) -> Result<Vec<Item>, String> {
    let pick = booking.pick();
    if pick.items.is_empty() || booking.pins.len() != pick.items.len() {
        return Err("invalid pick roster".into());
    }
    if admission.is_some_and(|grant| grant.common.items.len() != pick.items.len()) {
        return Err("invalid pick claim roster".into());
    }
    let inventory = Prerequisites::read(snapshot)?;
    let mut live = Vec::with_capacity(pick.items.len());
    for (item, pin) in pick.items.iter().zip(&booking.pins) {
        let row = inventory
            .member(&item.key)
            .ok_or("item_revision_unavailable")?;
        if let Some(hold) = inventory.parked(row).first() {
            return Err(format!("prerequisites: {hold}"));
        }
        if row["operator"] == true || row["operator"] == 1 || row["waits_on_operator"] == true {
            return Err("waits_for_owner".into());
        }
        let (epoch, revision) = if let Some(admission) = admission {
            let claimed = admission
                .common
                .items
                .iter()
                .find(|claimed| claimed.key == item.key)
                .ok_or("invalid pick claim roster")?;
            let epoch = pin.epoch.checked_add(1).ok_or("item_epoch_changed")?;
            if admission.detail.epochs.get(&item.key) != Some(&epoch)
                || row["state"] != "claimed"
                || row["claimed_by"] != admission.detail.claimant
                || row["lease_until"]
                    .as_str()
                    .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
                    .is_none_or(|until| until <= Utc::now())
            {
                return Err("item_epoch_changed".into());
            }
            (epoch, claimed.revision.as_str())
        } else {
            if taken(row) {
                return Err("item_claimed".into());
            }
            (pin.epoch, pin.revision.as_str())
        };
        if row["epoch"] != epoch {
            return Err("item_epoch_changed".into());
        }
        if row["updated_at"] != revision || definition(row) != pin.definition {
            return Err("item_revision_changed".into());
        }
        live.push(Item {
            key: item.key.clone(),
            epoch,
            revision: revision.into(),
        });
    }
    Ok(live)
}

/// Recheck the claimant's inputs at the native registration and first release boundaries.
pub(in crate::feeder) fn owner_check(
    home: &Path,
    env: &Env,
    booking: &Booking,
    admission: Option<&Receipt<Admission>>,
    end: Instant,
) -> Result<Vec<Item>, String> {
    let pick = booking.pick();
    controls(home, pick)?;
    let keeper = Keeper { env };
    let repo = Path::new(pick.card["repo"].as_str().ok_or("card.repo missing")?);
    let mut lead = None;
    for item in &pick.items {
        let (project, _) = item.key.split_once(':').ok_or("invalid pick roster")?;
        let row = json!({"key":item.key, "project":project});
        let (_, spec) = spec_for_item(repo, &keeper, &row, None, end)
            .map_err(|reason| format!("spec revision: {reason}"))?;
        lead.get_or_insert(spec);
    }
    if lead.as_ref() != Some(&pick.spec) {
        return Err("spec revision changed".into());
    }
    let (repo_id, addresses) =
        lane_repo::checked_destination_before(repo, "origin", Some(end), validate_origin)
            .map_err(|reason| format!("card.batch_steps.origin_urls: {reason}"))?;
    let steps = &pick.card["batch_steps"];
    if steps["origin_urls"] != json!(addresses) || steps["origin"] != addresses.fetch[0] {
        return Err("card.batch_steps.origin_urls changed".into());
    }
    lane_repo::check_batch_origin(
        &repo_id,
        steps["repo"].as_str().unwrap_or_default(),
        &addresses.fetch[0],
        steps["origin"].as_str(),
        env.get("GH_REPO").map(String::as_str),
        env.get("GH_HOST").map(String::as_str),
    )?;
    let snapshot = keeper.call_before("snapshot?fmt=json", None, Some(end))?;
    let live = item_check(booking, &snapshot, admission)?;
    controls(home, pick)?;
    Ok(live)
}

/// A new claim permits only its acknowledged epoch and revision at first release.
#[test]
fn first_release_rechecks_the_claim_and_prerequisites() {
    let key = "demo:ONE";
    let now = Utc::now();
    let row = json!({"key":key,"state":"claimed","epoch":11,"claimed_by":"fixture",
        "updated_at":now.to_rfc3339(),"lease_until":(now + chrono::Duration::minutes(5)).to_rfc3339(),
        "prerequisites_reviewed":true,"prerequisites":[]});
    let booking = Booking {
        sealed: pg_worker_core::run::chain_record_pick::Sealed::new(
            now,
            Ok(Pick {
                id: "run-pick".into(),
                items: vec![Item {
                    key: key.into(),
                    epoch: 10,
                    revision: "selected".into(),
                }],
                spec: Spec {
                    path: "fixture.md".into(),
                    digest: "fixture".into(),
                    commit: "1".repeat(40),
                },
                made: now.timestamp(),
                valid_until: now.timestamp() + 60,
                wish: "fixture".into(),
                card: json!({}),
                brief: String::new(),
            }),
        ),
        run: "run-attempt".into(),
        status: "status.txt".into(),
        pins: vec![pg_worker_core::run::chain_record_pick::booking::Pin {
            epoch: 10,
            revision: "selected".into(),
            definition: definition(&row),
        }],
        refused: false,
        unsent: false,
    };
    let admission = serde_json::from_value(json!({"schema":1,"batch_id":"run-pick",
        "writer_run_id":booking.run,"repository":"demo/project","claimant":"fixture",
        "epochs":{(key):11},"branch":"refs/heads/lane/fixture","base_commit":"1".repeat(40),
        "computer":"fixture","time":now,"attempt":1,"state":"admitted",
        "items":[{"key":key,"revision":row["updated_at"]}]}))
    .unwrap();
    let check = |row: &Value| item_check(&booking, &json!({"items":[row]}), Some(&admission));
    check(&row).unwrap();
    for (field, changed, refusal) in [
        ("epoch", json!(12), "item_epoch_changed"),
        ("updated_at", json!("new revision"), "item_revision_changed"),
        ("note", json!("changed definition"), "item_revision_changed"),
        (
            "prerequisites",
            json!([{"kind":"owner_data","input_id":"missing","owner":"fixture","resolution":null}]),
            "prerequisites",
        ),
    ] {
        let mut edited = row.clone();
        edited[field] = changed;
        assert!(check(&edited).unwrap_err().starts_with(refusal), "{field}");
    }
}
