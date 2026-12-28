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

#[cfg(target_os = "linux")]
pub(crate) use revision::{revisions, RevisionCheck};

#[cfg(target_os = "linux")]
mod revision {
    use pg_spawnd::lane_keeper::{claim_events, claim_item, claim_snapshot};
    use pg_worker_core::run::{
        chain_record::{self, Admission, Pick, Receipt},
        lifecycle,
        record::run_dir,
        record_file::read_json,
    };
    use serde_json::Value;
    use std::{path::Path, time::Instant};

    pub(crate) struct RevisionCheck {
        pick: Receipt<Pick>,
        before: Value,
    }

    impl RevisionCheck {
        /// Refuse a stale pick before claiming and keep the committed snapshot for the post-claim check.
        pub(crate) fn capture(
            state: &Path,
            card: &Value,
            deadline: Instant,
        ) -> Result<Option<Self>, String> {
            if card["chain_pick"].is_null() {
                return Ok(None);
            }
            let pick: Receipt<Pick> = serde_json::from_value(card["chain_pick"].clone())
                .map_err(|_| "invalid chain_pick on the launch card")?;
            let [item] = pick.common.items.as_slice() else {
                return Err("pick must name one item".into());
            };
            let before =
                claim_snapshot(deadline, true).map_err(|error| format!("{}: {error}", item.key))?;
            let changed = || format!("pick revision changed for {}", item.key);
            let row = item_row(&before, &item.key).ok_or_else(changed)?;
            if row["state"] != "open" || !pick.detail.matches_item(item, row) {
                return Err(changed());
            }
            if let Some(run) = &pick.detail.previous_unstarted_run {
                verify_return(state, run, &pick, row, &before, deadline)
                    .map_err(|error| format!("{}: {error}", item.key))?;
            }
            Ok(Some(Self { pick, before }))
        }
    }

    /// A retry can consume only the release of the previous attempt's own claim.
    fn verify_return(
        state: &Path,
        run: &str,
        pick: &Receipt<Pick>,
        row: &Value,
        snapshot: &Value,
        deadline: Instant,
    ) -> Result<(), String> {
        let changed =
            || "pick revision does not come from its previous claim and return".to_owned();
        let prior = chain_record::read::<Pick>(state, run)
            .map_err(|_| changed())?
            .ok_or_else(changed)?;
        let admission = chain_record::read::<Admission>(state, run)
            .map_err(|_| changed())?
            .ok_or_else(changed)?;
        let path = run_dir(state, run)
            .map_err(|_| changed())?
            .join("record.json");
        let record = read_json(&path).map_err(|_| changed())?;
        let item = &pick.common.items[0];
        let epoch = admission.detail.epochs.get(&item.key).copied();
        if prior.pick_digest() != pick.pick_digest()
            || record["run_id"] != run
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
        let from = admission.detail.pick_claim_seq.ok_or_else(changed)?;
        let through = snapshot["head_seq"]
            .as_u64()
            .filter(|seq| *seq > from)
            .ok_or_else(changed)?;
        let actor = &admission.detail.claimant;
        verify_events(from, through, &item.key, deadline, |event| {
            event["type"] == "released"
                && event["actor"] == *actor
                && event["ts"] == row["updated_at"]
        })?;
        verify_last_activity(row, "released", actor, deadline)
    }

    /// Save the authorized revision after proving that the new epoch belongs to that revision.
    pub(crate) fn revisions(
        check: Option<RevisionCheck>,
        after: &Value,
        claimant: &str,
        live: Vec<String>,
        deadline: Instant,
    ) -> Result<(Vec<String>, Option<u64>), String> {
        let Some(check) = check else {
            return Ok((live, None));
        };
        let item = &check.pick.common.items[0];
        let key = &item.key;
        let changed = || format!("pick revision changed for {key}");
        if live.len() != 1 {
            return Err(changed());
        }
        let prior = item_row(&check.before, key).ok_or_else(changed)?;
        let current = item_row(after, key).ok_or_else(changed)?;
        let next_epoch = prior["epoch"]
            .as_u64()
            .and_then(|epoch| epoch.checked_add(1));
        if next_epoch != current["epoch"].as_u64()
            || Pick::item_start_digest(prior) != Pick::item_start_digest(current)
        {
            return Err(changed());
        }
        let from = check.before["head_seq"].as_u64().ok_or_else(changed)?;
        let through = after["head_seq"]
            .as_u64()
            .filter(|seq| *seq > from)
            .ok_or_else(changed)?;
        // A successful new grant on an open item writes one Keeper event and advances
        // updated_at. When other events also intervened, verify the selected item's history.
        let seq = if through - from == 1 {
            through
        } else {
            let seq = verify_events(from, through, key, deadline, |row| {
                row["type"] == "claimed"
                    && row["actor"] == claimant
                    && row["payload"]["epoch"] == current["epoch"]
                    && row["ts"] == current["updated_at"]
            })
            .map_err(|error| format!("{key}: {error}"))?;
            verify_last_activity(current, "claimed", claimant, deadline)
                .map_err(|error| format!("{key}: {error}"))?;
            seq
        };
        Ok((vec![item.revision.clone()], Some(seq)))
    }

    /// Find an item in the exact committed snapshot used to check the grant.
    fn item_row<'a>(snapshot: &'a Value, key: &str) -> Option<&'a Value> {
        snapshot["items"]
            .as_array()?
            .iter()
            .find(|item| item["key"] == key)
    }

    /// Walk the Keeper cursor across hidden events, accepting exactly one matching event for the item.
    fn verify_events(
        mut cursor: u64,
        through: u64,
        key: &str,
        deadline: Instant,
        matches_event: impl Fn(&Value) -> bool,
    ) -> Result<u64, String> {
        let missing = || "Keeper events cannot prove the pick revision".to_owned();
        let mut matching = None;
        while cursor < through {
            let page = claim_events(cursor, deadline)?;
            let end = page["next_cursor"]
                .as_u64()
                .filter(|next| *next > cursor)
                .ok_or_else(missing)?
                .min(through);
            let mut previous = cursor;
            for row in page["rows"].as_array().ok_or_else(missing)? {
                let seq = row["seq"].as_u64().ok_or_else(missing)?;
                if seq > end {
                    break;
                }
                if seq <= previous {
                    return Err(missing());
                }
                previous = seq;
                if row["key"] == key {
                    if matching.is_some() || !matches_event(row) {
                        return Err("pick revision changed during claim or return".into());
                    }
                    matching = Some(seq);
                }
            }
            cursor = end;
        }
        matching.ok_or_else(missing)
    }

    /// The audience-filtered page cannot hide a newer event from the item's own show view.
    fn verify_last_activity(
        snapshot: &Value,
        kind: &str,
        actor: &str,
        deadline: Instant,
    ) -> Result<(), String> {
        let key = snapshot["key"].as_str().ok_or("missing pick item key")?;
        let item = claim_item(key, deadline)?;
        let last = &item["last_activity"];
        if item["key"] != key
            || item["state"] != snapshot["state"]
            || item["epoch"] != snapshot["epoch"]
            || item["claimed_by"] != snapshot["claimed_by"]
            || last["type"] != kind
            || last["actor"] != actor
            || last["at"] != snapshot["updated_at"]
        {
            return Err("pick revision changed during claim or return".into());
        }
        Ok(())
    }
}
