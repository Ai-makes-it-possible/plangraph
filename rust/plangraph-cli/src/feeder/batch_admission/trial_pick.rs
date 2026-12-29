//! Require the sealed local authorization before admitting a single-item trial batch.

use crate::feeder::Env;
use pg_worker_core::run::chain_record::{Pick, Receipt, PICK_NOT_STORED};
use serde_json::Value;
use std::path::Path;

/// Verify a named pick before applying the single-item size rule.
pub(super) fn admit(env: &Env, card: &Value) -> Result<bool, String> {
    let Some(pick) = Receipt::<Pick>::from_batch_card(card)? else {
        return Ok(false);
    };
    let home = env.get("HOME").ok_or(PICK_NOT_STORED)?;
    pick.check_local_dispatch(Path::new(home), card)?;
    Ok(true)
}
