//! Read the existing routing store's unscoped limit for the native Codex writer.

use rusqlite::{Connection, OpenFlags};
use std::{path::Path, time::Duration};

/// This is the model key passed by the native writer to `quota-result`.
const WRITER_MODEL: &str = "gpt-6.2-sol";
/// The routing store's retry window for a 429 without a provider reset.
const RESETLESS_429_SECONDS: f64 = 600.0;

/// Return the latest effective reset of a still-booked provider refusal.
/// Recovery renames the source in the store. A successful real call supersedes
/// earlier bookings, while a liveness probe alone does not exercise quota.
pub(in crate::feeder) fn active_until(home: &Path, now: i64) -> Option<f64> {
    let path = crate::paths::state(home).join("leg-state.sqlite");
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    db.busy_timeout(Duration::ZERO).ok()?;
    db.query_row(
        "SELECT max(COALESCE(booking.reset_at, booking.ts + ?3))
         FROM leg_events AS booking
         WHERE booking.leg_key = ?1 AND booking.account IS NULL AND booking.combo IS NULL
           AND booking.source IN ('provider-response', 'harness-stderr')
           AND booking.status IN (429, 402) AND booking.ts <= ?2
           AND (booking.reset_at > ?2 OR (booking.status = 429 AND booking.reset_at IS NULL
                AND booking.ts + ?3 > ?2))
           AND NOT EXISTS (
               SELECT 1 FROM leg_events AS serving
               WHERE serving.leg_key = ?1 AND serving.account IS NULL AND serving.combo IS NULL
                 AND serving.status = 200 AND serving.source = 'provider-probe'
                 AND serving.caller NOT IN ('leg-probe', 'review-probe') AND serving.ts <= ?2
                 AND (serving.ts, serving.id) > (booking.ts, booking.id)
           )",
        (WRITER_MODEL, now, RESETLESS_429_SECONDS),
        |row| row.get::<_, Option<f64>>(0),
    )
    .ok()
    .flatten()
}
