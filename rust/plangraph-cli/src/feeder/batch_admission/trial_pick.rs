//! Verify a trial pick's single-item size against the feeder's saved authorization before
//! forwarding. On the marked receiving host, verify the carried pick, digest, roster and
//! step pins together without reading the feeder's state.

use crate::feeder::{picks, sources::host_override, Env};
use pg_worker_core::run::chain_record::{Pick, Receipt};
use serde_json::Value;
use std::path::Path;

/// Verify a named pick before applying the single-item size rule.
pub(super) fn admit(env: &Env, card: &Value) -> Result<bool, String> {
    read(env, card).map_err(|reason| format!("batch_size: {reason}"))
}

/// Require a dispatching pick on the sender and a consistent carried pick on the placed host.
fn read(env: &Env, card: &Value) -> Result<bool, String> {
    let Some(delivered) = Receipt::<Pick>::from_batch_card(card)? else {
        return Ok(false);
    };
    if host_override(env)
        .is_some_and(|host| env.get("PLANGRAPH_PLACED_HOST").map(String::as_str) == Some(host))
    {
        return Ok(true);
    }
    let home = env.get("HOME").ok_or("feeder home unavailable")?;
    let state = picks::state_path(Path::new(home));
    let key = &delivered.common.batch_id;
    let saved = picks::Saved::read(&state, key)?.ok_or("no stored trial pick")?;
    if saved.receipt.common.state != "dispatching" || delivered != saved.record_for_run(key) {
        return Err("launch card differs from the stored trial pick".into());
    }
    Ok(true)
}
