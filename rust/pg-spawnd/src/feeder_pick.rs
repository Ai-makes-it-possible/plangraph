//! Verify a named feeder pick on the placed host and publish its owner receipt.
use pg_worker_core::run::chain_record::{self, Admission, Pick, Receipt};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{path::Path, time::Instant};

/// Check the original pick and brief as values before its named registration can claim or replay.
pub(crate) fn request(card: &Value, prompt: &str) -> Result<Option<Receipt<Pick>>, String> {
    let Some(pick) = Receipt::<Pick>::from_batch_card(card)? else {
        return Ok(None);
    };
    let batch = &pick.common.batch_id;
    if pick.detail.brief_digest != format!("{:x}", Sha256::digest(prompt)) {
        return Err("pick brief digest differs from the launch brief".into());
    }
    pick.authorize(batch)
        .map(Some)
        .map_err(|error| error.to_string())
}

pub(crate) struct VerifiedPick<'a> {
    receipt: &'a Receipt<Pick>,
    base_commit: String,
}

impl<'a> VerifiedPick<'a> {
    /// Resolve the named pick's base before acquiring any registration lock or claim.
    pub(crate) fn resolve(
        receipt: &'a Receipt<Pick>,
        card: &Value,
        deadline: Instant,
    ) -> Result<Self, String> {
        let base_commit = Receipt::<Pick>::resolve_batch_base(card, Some(deadline))?;
        Ok(Self {
            receipt,
            base_commit,
        })
    }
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

/// Publish the placed run's pick before the first owner lifecycle row can refer to it.
pub(crate) fn publish(
    state: &Path,
    card: &Value,
    record: &Value,
    verified: Option<&VerifiedPick<'_>>,
) -> Result<(), String> {
    let Some(verified) = verified else {
        return Ok(());
    };
    let pick = verified.receipt;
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
        || admission.detail.base_commit != verified.base_commit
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
    use pg_worker_core::run::chain_record::{Pick, Receipt};
    use serde_json::Value;
    use std::time::Instant;

    pub(crate) struct RevisionCheck {
        pick: Receipt<Pick>,
        before: Option<Value>,
    }

    impl RevisionCheck {
        /// Refuse a stale pick before claiming and keep the committed snapshot for the post-claim check.
        pub(crate) fn capture(
            card: &Value,
            own: bool,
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
            let before = if own {
                let snapshot = pg_spawnd::lane_keeper::claim_snapshot(deadline, true)
                    .map_err(|error| format!("{}: {error}", item.key))?;
                let changed = || format!("pick revision changed for {}", item.key);
                let row = item_row(&snapshot, &item.key).ok_or_else(changed)?;
                if row["state"] != "open" || !pick.detail.matches_item(item, row) {
                    return Err(changed());
                }
                Some(snapshot)
            } else {
                None
            };
            Ok(Some(Self { pick, before }))
        }
    }

    /// Save the authorized revision after proving that the new epoch belongs to that revision.
    pub(crate) fn revisions(
        check: Option<RevisionCheck>,
        after: &Value,
        claimant: &str,
        live: Vec<String>,
        deadline: Instant,
    ) -> Result<Vec<String>, String> {
        let Some(check) = check else {
            return Ok(live);
        };
        let item = &check.pick.common.items[0];
        let key = &item.key;
        let changed = || format!("pick revision changed for {key}");
        let [live_revision] = live.as_slice() else {
            return Err(changed());
        };
        if let Some(before) = &check.before {
            let prior = item_row(before, key).ok_or_else(changed)?;
            let current = item_row(after, key).ok_or_else(changed)?;
            let next_epoch = prior["epoch"]
                .as_u64()
                .and_then(|epoch| epoch.checked_add(1));
            if next_epoch != current["epoch"].as_u64()
                || Pick::item_start_digest(prior) != Pick::item_start_digest(current)
            {
                return Err(changed());
            }
            let from = before["head_seq"].as_u64().ok_or_else(changed)?;
            let through = after["head_seq"]
                .as_u64()
                .filter(|seq| *seq > from)
                .ok_or_else(changed)?;
            // A successful new grant on an open item writes one Keeper event and advances
            // updated_at. When other events also intervened, verify the selected item's history.
            if through - from > 1 {
                verify_events(from, through, claimant, current, deadline)
                    .map_err(|error| format!("{key}: {error}"))?;
            }
        } else if live_revision != &item.revision {
            return Err(changed());
        }
        Ok(vec![item.revision.clone()])
    }

    /// Find an item in the exact committed snapshot used to check the grant.
    fn item_row<'a>(snapshot: &'a Value, key: &str) -> Option<&'a Value> {
        snapshot["items"]
            .as_array()?
            .iter()
            .find(|item| item["key"] == key)
    }

    /// Confirm a complete event window with one own claim and no other event for this item.
    fn verify_events(
        mut cursor: u64,
        through: u64,
        claimant: &str,
        current: &Value,
        deadline: Instant,
    ) -> Result<(), String> {
        let missing = || "Keeper events cannot prove the pick revision".to_owned();
        let mut claim_seen = false;
        while cursor < through {
            let page = pg_spawnd::lane_keeper::claim_events(cursor, deadline)?;
            let end = page["next_cursor"]
                .as_u64()
                .filter(|next| *next > cursor)
                .ok_or_else(missing)?
                .min(through);
            for row in page["rows"].as_array().ok_or_else(missing)? {
                let seq = row["seq"].as_u64().ok_or_else(missing)?;
                if seq > end {
                    break;
                }
                if seq != cursor + 1 {
                    return Err(missing());
                }
                cursor = seq;
                if row["key"] == current["key"] {
                    if claim_seen
                        || row["type"] != "claimed"
                        || row["actor"] != claimant
                        || row["payload"]["epoch"] != current["epoch"]
                        || row["ts"] != current["updated_at"]
                    {
                        return Err("pick revision changed during claim".into());
                    }
                    claim_seen = true;
                }
            }
            if cursor != end {
                return Err(missing());
            }
        }
        if claim_seen {
            Ok(())
        } else {
            Err(missing())
        }
    }
}
