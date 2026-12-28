//! Verify a named feeder pick from the local store and publish its owner receipt.
use pg_worker_core::run::chain_record::{self, Admission, Pick, Receipt};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;

/// Check the original pick and brief as values before its named registration can claim or replay.
pub(crate) fn request(card: &Value, prompt: &str) -> Result<Option<Receipt<Pick>>, String> {
    let Some(pick) = Receipt::<Pick>::from_batch_card(card)? else {
        return Ok(None);
    };
    let home = std::env::var_os("HOME").ok_or(chain_record::PICK_NOT_STORED)?;
    pick.check_local_dispatch(Path::new(&home))?;
    let batch = &pick.common.batch_id;
    if pick.detail.brief_digest != format!("{:x}", Sha256::digest(prompt)) {
        return Err("pick brief digest differs from the launch brief".into());
    }
    pick.authorize(batch)
        .map(Some)
        .map_err(|error| error.to_string())
}

/// Refuse reuse of a registration when the caller changed its original authorization.
pub(crate) fn check_replay(
    state: &Path,
    run: &str,
    pick: Option<&Receipt<Pick>>,
) -> Result<(), String> {
    let saved = chain_record::read::<Pick>(state, run).map_err(|error| error.to_string())?;
    let expected = pick
        .map(|pick| pick.authorize(run))
        .transpose()
        .map_err(|error| error.to_string())?;
    if saved != expected {
        return Err("saved launch pick or start authorization differs".into());
    }
    Ok(())
}

/// Publish the local run's pick before the first owner lifecycle row can refer to it.
pub(crate) fn publish(
    state: &Path,
    card: &Value,
    record: &Value,
    pick: Option<&Receipt<Pick>>,
) -> Result<(), String> {
    let Some(pick) = pick else {
        return Ok(());
    };
    let run = record["run_id"].as_str().ok_or("missing pick run ID")?;
    if card["admission_run_id"] != run {
        return Err("pick launch has no matching Keeper admission".into());
    }
    let admission = chain_record::read::<Admission>(state, run)
        .map_err(|error| error.to_string())?
        .ok_or("pick launch has no Keeper admission")?;
    if admission.common.batch_id != pick.common.batch_id
        || admission.common.repository != pick.common.repository
        || admission.common.items != pick.common.items
        || card["batch_steps"]["base"] != admission.detail.base_commit
    {
        return Err("pick launch differs from its Keeper admission".into());
    }
    let receipt = pick.authorize(run).map_err(|error| error.to_string())?;
    chain_record::write(state, &receipt).map_err(|error| error.to_string())
}
/// Carry the pick's original revision into admission after checking the claimant's item read.
#[cfg(target_os = "linux")]
pub(crate) fn revision(
    state: &Path,
    pick: Receipt<Pick>,
    snapshot: &Value,
) -> Result<Vec<String>, String> {
    use pg_worker_core::run::{lifecycle, record::run_dir, record_file::read_json};

    let [item] = pick.common.items.as_slice() else {
        return Err("pick must name one item".into());
    };
    let changed = || format!("pick revision changed for {}", item.key);
    let row = snapshot["items"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["key"] == item.key))
        .filter(|row| pick.detail.matches_item(row))
        .ok_or_else(changed)?;
    if let Some(run) = &pick.detail.previous_unstarted_run {
        let prior = chain_record::read::<Pick>(state, run)
            .ok()
            .flatten()
            .ok_or_else(changed)?;
        let admission = chain_record::read::<Admission>(state, run)
            .ok()
            .flatten()
            .ok_or_else(changed)?;
        let path = run_dir(state, run)
            .map_err(|_| changed())?
            .join("record.json");
        let record = read_json(&path).map_err(|_| changed())?;
        let epoch = admission
            .detail
            .epochs
            .get(&item.key)
            .and_then(|epoch| epoch.checked_add(1));
        if prior.pick_digest() != pick.pick_digest()
            || !record["ended"].is_number()
            || lifecycle::native_supervisor_started(&record)
            || lifecycle::native_handoff_released(&path)
            || admission.common.state != "released"
            || admission.common.batch_id != pick.common.batch_id
            || admission.common.items != pick.common.items
            || epoch.is_none()
            || epoch != row["epoch"].as_u64()
            || !admission
                .detail
                .launch_claimed
                .as_ref()
                .is_some_and(|keys| keys.contains(&item.key))
        {
            return Err(changed());
        }
    } else if pick
        .detail
        .item_epoch
        .and_then(|epoch| epoch.checked_add(1))
        .is_none_or(|epoch| row["epoch"] != epoch)
    {
        return Err(changed());
    }
    Ok(vec![item.revision.clone()])
}
