//! Verify a trial pick's single-item size against its saved authorization.

use crate::feeder::{picks, Env};
use pg_worker_core::run::chain_record::{Pick, Receipt};
use serde_json::Value;
use std::path::Path;

/// Verify the card with the placed launcher's comparison and confirm the stored pick.
pub(super) fn admit(env: &Env, card: &Value) -> Result<bool, String> {
    read(env, card).map_err(|reason| format!("batch_size: {reason}"))
}

/// Only the feeder's currently dispatching authorization qualifies for the one-item size.
fn read(env: &Env, card: &Value) -> Result<bool, String> {
    let Some(delivered) = Receipt::<Pick>::from_batch_card(card)? else {
        return Ok(false);
    };
    let home = env.get("HOME").ok_or("feeder home unavailable")?;
    let state = picks::state_path(Path::new(home));
    let key = &delivered.common.batch_id;
    let saved = picks::Saved::read(&state, key)?.ok_or("no stored trial pick")?;
    if saved.receipt.common.state != "dispatching" || delivered != saved.record_for_run(key) {
        return Err("launch card differs from the stored trial pick".into());
    }
    Ok(true)
}
