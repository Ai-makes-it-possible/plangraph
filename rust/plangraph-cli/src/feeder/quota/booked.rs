//! Project active Codex limit events from the routing store.

use crate::feeder::Env;
use pg_worker_core::spawn_state::routing_ledger;
use pg_worker_core::usage_evidence::MAX_AGE_SECONDS;
use rusqlite::{Connection, OpenFlags};
use std::{collections::BTreeMap, fs, io, path::Path, time::Duration};

/// Keep reset-less 429 and 402 events for the routing store's reprobe window.
const RESETLESS_SECONDS: f64 = 600.0;

#[derive(Default)]
pub(in crate::feeder) struct Limits {
    pub native_until: Option<f64>,
    pub accounts: BTreeMap<String, f64>,
}

/// Native cards have no combo. An account-scoped limit excludes only that account.
/// Harness limits are written to every Codex alias for the same credential scope.
/// Direct provider responses without an account only apply to the native model.
/// A booking older than `max_age` seconds, never more than six hours, is unknown.
pub(in crate::feeder) fn active_limits(
    home: &Path,
    env: &Env,
    now: i64,
    max_age: i64,
) -> Result<Limits, String> {
    let path = routing_ledger(env.get("XDG_STATE_HOME").map(std::ffi::OsStr::new), || {
        Some(home.to_owned())
    })
    .ok_or("cannot resolve routing ledger")?;
    match fs::metadata(&path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err("routing state is not a regular file".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Limits::default()),
        Err(error) => return Err(error.to_string()),
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| error.to_string())?;
    db.busy_timeout(Duration::from_millis(150))
        .map_err(|error| error.to_string())?;

    // A real success on any Codex alias clears the harness fan-out in that scope.
    // A scheduled probe can clear it only when the store explicitly retired a
    // captured sibling as part of quota recovery. Use the first reservation
    // after that sibling as a conservative boundary for the recovered evidence.
    let mut query = db.prepare(
        "WITH codex AS NOT MATERIALIZED (
             SELECT * FROM leg_events
             WHERE (leg_key GLOB 'gpt-*' AND instr(leg_key, '/') = 0)
                OR leg_key GLOB 'cx-gpt-*' OR leg_key GLOB 'omniroute/cx-gpt-*'
         )
         SELECT booking.account, max(COALESCE(booking.reset_at, booking.ts + ?2))
         FROM codex AS booking
         WHERE booking.combo IS NULL
           AND (booking.account IS NOT NULL OR booking.source = 'harness-stderr'
                OR booking.leg_key = 'gpt-6.2-sol')
           AND booking.source IN ('provider-response', 'harness-stderr')
           AND booking.status IN (429, 402) AND booking.ts < ?1 + 1
           AND booking.ts >= ?1 - ?3
           AND COALESCE(booking.reset_at, booking.ts + ?2) > ?1
           AND NOT EXISTS (
               SELECT 1 FROM codex AS serving
               WHERE serving.account IS booking.account AND serving.combo IS booking.combo
                 AND serving.status = 200 AND serving.source = 'provider-probe'
                 AND serving.ts < ?1 + 1
                 AND (serving.ts, serving.id) > (booking.ts, booking.id)
                 AND (
                     (serving.caller NOT IN ('leg-probe', 'review-probe')
                      AND (serving.leg_key = booking.leg_key OR booking.source = 'harness-stderr'))
                     OR (booking.source = 'harness-stderr' AND serving.caller = 'review-probe'
                         AND EXISTS (
                         SELECT 1 FROM codex AS recovered
                         JOIN codex AS reservation ON reservation.leg_key = serving.leg_key
                         WHERE recovered.leg_key = serving.leg_key
                           AND recovered.account IS booking.account AND recovered.combo IS booking.combo
                           AND recovered.source = 'recovered-harness-stderr'
                           AND recovered.status = 429
                           AND reservation.source = 'quota-reprobe'
                           AND reservation.account IS booking.account AND reservation.combo IS booking.combo
                           AND (reservation.ts, reservation.id) > (booking.ts, booking.id)
                           AND (reservation.ts, reservation.id) < (serving.ts, serving.id)
                           AND reservation.id = (
                               SELECT first.id FROM codex AS first
                               WHERE first.leg_key = recovered.leg_key
                                 AND first.source = 'quota-reprobe'
                                 AND first.account IS recovered.account AND first.combo IS recovered.combo
                                 AND (first.ts, first.id) > (recovered.ts, recovered.id)
                               ORDER BY first.ts, first.id LIMIT 1
                           )
                     ))
                 )
           )
         GROUP BY booking.account",
    ).map_err(|error| error.to_string())?;
    let rows = query
        .query_map(
            (now, RESETLESS_SECONDS, max_age.min(MAX_AGE_SECONDS)),
            |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, f64>(1)?)),
        )
        .map_err(|error| error.to_string())?;
    let mut limits = Limits::default();
    for row in rows {
        let (account, until) = row.map_err(|error| error.to_string())?;
        if let Some(account) = account {
            limits.accounts.insert(account, until);
        } else {
            limits.native_until = Some(until);
        }
    }
    Ok(limits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_booking_older_than_the_hosts_limit_is_unknown() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".local/state/plangraph");
        fs::create_dir_all(&dir).unwrap();
        let now = 1_800_000_000_i64;
        Connection::open(dir.join("leg-state.sqlite"))
            .unwrap()
            .execute_batch(&format!(
                "CREATE TABLE leg_events (id INTEGER PRIMARY KEY, leg_key, account, combo,
                   status, reset_at, ts, caller, source);
                 INSERT INTO leg_events (leg_key, status, reset_at, ts, source)
                   VALUES ('gpt-6.2-sol', 429, {}, {}, 'provider-response');",
                now + 86_400,
                now - 4 * 3_600
            ))
            .unwrap();
        let until = |max_age| {
            active_limits(home.path(), &Env::default(), now, max_age)
                .unwrap()
                .native_until
        };
        assert_eq!(until(10_800), None);
        assert_eq!(until(21_600), Some((now + 86_400) as f64));
    }
}
