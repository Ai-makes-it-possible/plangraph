//! Project active Codex limit events from the routing store.

use crate::feeder::Env;
use rusqlite::{Connection, OpenFlags};
use std::{fs, io, path::Path, time::Duration};

/// Keep reset-less 429 and 402 events for the routing store's reprobe window.
const RESETLESS_SECONDS: f64 = 600.0;

/// Return the latest effective reset of a still-booked provider refusal.
/// The spawner records bare native GPT models, `cx` route IDs and OmniRoute `cx`
/// model names. Account and combo qualify recovery, since a 200 in one scope
/// cannot clear a booking written in another. Recovered sources are retired.
/// The tick clock reports whole seconds, so events within its current second are visible.
pub(in crate::feeder) fn active_until(
    home: &Path,
    env: &Env,
    now: i64,
) -> Result<Option<f64>, String> {
    let state_home = env
        .get("XDG_STATE_HOME")
        .map_or_else(|| home.join(".local/state"), Into::into);
    let path = state_home.join("plangraph/leg-state.sqlite");
    match fs::metadata(&path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err("routing state is not a regular file".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| error.to_string())?;
    db.busy_timeout(Duration::from_millis(150))
        .map_err(|error| error.to_string())?;
    db.query_row(
        "SELECT max(COALESCE(booking.reset_at, booking.ts + ?2))
         FROM leg_events AS booking
         WHERE ((booking.leg_key GLOB 'gpt-*' AND instr(booking.leg_key, '/') = 0)
              OR booking.leg_key GLOB 'cx-gpt-*'
              OR booking.leg_key GLOB 'omniroute/cx-gpt-*')
           AND booking.source IN ('provider-response', 'harness-stderr')
           AND booking.status IN (429, 402) AND booking.ts < ?1 + 1
           AND COALESCE(booking.reset_at, booking.ts + ?2) > ?1
           AND NOT EXISTS (
               SELECT 1 FROM leg_events AS serving
               WHERE serving.leg_key = booking.leg_key
                 AND serving.account IS booking.account AND serving.combo IS booking.combo
                 AND serving.status = 200 AND serving.source = 'provider-probe'
                 AND serving.caller NOT IN ('leg-probe', 'review-probe') AND serving.ts < ?1 + 1
                 AND (serving.ts, serving.id) > (booking.ts, booking.id)
           )",
        (now, RESETLESS_SECONDS),
        |row| row.get::<_, Option<f64>>(0),
    )
    .map_err(|error| error.to_string())
}
