//! The chain receipt that tells the queue and the page which pick a run was started for.

use super::*;
use chrono::{DateTime, Utc};
use pg_worker_core::run::{
    chain_record::{Common, Item as Rostered, Pick as Given},
    chain_record_pick::content_digest,
};

const GIVEN_BY: &str = "plangraph feed start-pick";
pub(super) const DIED: &str = "the start ended before native registration";

/// Publish `chain/pick.json` for a booked attempt before the spawner is asked.
pub(super) fn publish(spawner: &Path, booked: &Booking) -> Result<(), String> {
    let pick = booked.pick();
    if pick.items.is_empty() || booked.pins.len() != pick.items.len() {
        return Err("invalid pick roster".into());
    }
    let repository = pick.card["batch_steps"]["repo"]
        .as_str()
        .ok_or("pick_repository_unavailable")?;
    let at = |seconds| DateTime::from_timestamp(seconds, 0).ok_or("pick_time_invalid");
    let receipt = Receipt {
        common: Common {
            schema: chain_record::SCHEMA,
            batch_id: pick.id.clone(),
            writer_run_id: booked.run.clone(),
            repository: repository.into(),
            items: pick
                .items
                .iter()
                .zip(&booked.pins)
                .map(|(item, pin)| Rostered {
                    key: item.key.clone(),
                    revision: pin.revision.clone(),
                })
                .collect(),
            time: Utc::now(),
            attempt: 1,
            state: "picked".into(),
            reason: None,
        },
        detail: Given {
            wish: json!(pick.wish),
            card_digest: content_digest(pick.card.clone()),
            brief_digest: content_digest(json!(pick.brief)),
            created: at(pick.made)?,
            expires: at(pick.valid_until)?,
            start_given_by: GIVEN_BY.into(),
        },
    };
    chain_record::write(spawner, &receipt)
        .map_err(|error| format!("pick_receipt_unwritable: {error}"))
}

/// Take the receipt of an attempt back when its writer never registered.
/// A failure is reported and never blocks the pick itself.
pub(super) fn withdraw(spawner: &Path, booked: &Booking, reason: &str) {
    let result = (|| {
        let Some(mut receipt) = chain_record::read::<Given>(spawner, &booked.run)
            .map_err(|error| error.to_string())?
            .filter(|receipt| receipt.common.state == "picked")
        else {
            return Ok(());
        };
        receipt.common.attempt += 1;
        receipt.common.time = Utc::now();
        receipt.common.state = "withdrawn".into();
        receipt.common.reason = Some(
            if reason.trim().is_empty() {
                DIED
            } else {
                reason
            }
            .into(),
        );
        chain_record::write(spawner, &receipt).map_err(|error| error.to_string())
    })();
    if let Err(error) = result {
        eprintln!("pick receipt for {}: {error}", booked.run);
    }
}

/// True once the supervisor acknowledged the owner's handoff, so the writer may have run.
pub(super) fn handoff_acknowledged(spawner: &Path, run: &str) -> bool {
    pg_worker_core::run::record::run_dir(spawner, run)
        .ok()
        .and_then(|directory| fs::read(directory.join("batch-handoff.json")).ok())
        .is_some_and(|bytes| bytes.trim_ascii() == b"true")
}
