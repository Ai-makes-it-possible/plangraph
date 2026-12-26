//! The local probe evidence store shared with the route adapter.
use pg_worker_core::run::record_io;
use rusqlite::{params, Connection, TransactionBehavior};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const RECOVERY_CALLER: &str = "despite-limit";
const RECOVERY_SECONDS: f64 = 30. * 60.;
const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS leg_events (
    id INTEGER PRIMARY KEY, leg_key TEXT, account TEXT, combo TEXT, status INTEGER,
    body_excerpt TEXT, retry_after_s REAL, reset_at REAL, ts REAL, caller TEXT, source TEXT
)";

/// Resolve the same ledger location as the Python routing adapter.
pub(super) fn path() -> Result<PathBuf, String> {
    pg_worker_core::spawn_state::routing_ledger(
        std::env::var_os("XDG_STATE_HOME").as_deref(),
        std::env::home_dir,
    )
    .ok_or_else(|| "cannot resolve routing ledger".into())
}

/// Open the routing ledger, creating it privately where needed.
pub(super) fn open(path: &Path) -> Result<Connection, String> {
    let parent = path
        .parent()
        .ok_or("routing ledger has no parent directory")?;
    record_io::ensure_private_dir(parent).map_err(|e| e.to_string())?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Err(error) = options.open(path) {
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(error.to_string());
        }
    }
    if !std::fs::symlink_metadata(path)
        .map_err(|e| e.to_string())?
        .file_type()
        .is_file()
    {
        return Err("leg state is not a regular file".into());
    }
    let db = Connection::open(path).map_err(|e| e.to_string())?;
    db.busy_timeout(Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    db.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
    Ok(db)
}

/// Reserve one request per local leg and capture the boundary for superseding old events.
pub(super) fn reserve(db: &mut Connection, leg: &str, now: f64) -> Result<i64, String> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let last = tx.query_row(
        "SELECT max(ts) FROM leg_events WHERE leg_key=?1 AND status=0 AND caller=?2 AND source='quota-reprobe'",
        (leg, RECOVERY_CALLER), |row| row.get::<_, Option<f64>>(0),
    ).map_err(|e| e.to_string())?;
    if let Some(at) = last.filter(|at| now < at + RECOVERY_SECONDS) {
        return Err(format!(
            "recovery probe cooldown for {leg} until epoch {}",
            at + RECOVERY_SECONDS
        ));
    }
    tx.execute(
        "INSERT INTO leg_events (leg_key,status,ts,caller,source) VALUES (?1,0,?2,?3,'quota-reprobe')",
        (leg, now, RECOVERY_CALLER),
    ).map_err(|e| e.to_string())?;
    let id = tx.last_insert_rowid();
    tx.commit().map_err(|e| e.to_string())?;
    Ok(id)
}

/// Release only this reservation after a refusal that could not have reached the provider.
pub(super) fn release(db: &Connection, reservation: i64) -> Result<(), String> {
    db.execute(
        "DELETE FROM leg_events WHERE id=?1 AND status=0 AND caller=?2 AND source='quota-reprobe'",
        (reservation, RECOVERY_CALLER),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Book a completed writer turn for the model and scope that the run actually used.
pub(crate) fn writer_success(
    path: &Path,
    leg: &str,
    account: Option<&str>,
    combo: Option<&str>,
    started: f64,
) -> Result<(), String> {
    open(path)?
        .execute(
            "INSERT INTO leg_events (leg_key,account,combo,status,ts,caller,source)
         VALUES (?1,?2,?3,200,?4,'native-writer:first-turn','provider-probe')",
            (leg, account, combo, started),
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

struct ProbeEvent {
    key: String,
    status: i64,
    body: String,
    retry: Option<f64>,
    reset: Option<f64>,
    ts: f64,
    caller: String,
    source: String,
}

/// Read only the latest unscoped observation for each key and source written by the probe.
fn observations(path: &Path) -> Result<Vec<ProbeEvent>, rusqlite::Error> {
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = db.prepare(
        "SELECT leg_key,status,coalesce(body_excerpt,''),retry_after_s,reset_at,ts,caller,source
         FROM leg_events WHERE id IN (
             SELECT max(id) FROM leg_events WHERE account IS NULL AND combo IS NULL
             AND source IN ('provider-probe','liveness-probe','review-liveness-probe',
                            'probe_failed_leg_serving','harness-stderr','provider-response')
             GROUP BY leg_key,source)
         ORDER BY id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(ProbeEvent {
            key: row.get(0)?,
            status: row.get(1)?,
            body: row.get(2)?,
            retry: row.get(3)?,
            reset: row.get(4)?,
            ts: row.get(5)?,
            caller: row.get(6)?,
            source: row.get(7)?,
        })
    })?;
    rows.collect()
}

/// Publish the staging result atomically. Probe passes keep their ordinary caller so that
/// a later booking or a booking in another account or combo still takes precedence.
pub(super) fn finish(
    db: &mut Connection,
    probe: &Path,
    reservation: i64,
    ok: bool,
) -> Result<(), String> {
    let events = observations(probe).map_err(|e| e.to_string())?;
    if ok
        && !events
            .iter()
            .any(|e| e.status == 200 && e.source == "provider-probe")
    {
        return Err("successful probe did not leave a provider observation".into());
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    for event in events
        .into_iter()
        .filter(|event| (event.status == 200) == ok)
    {
        publish(&tx, &event, reservation).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

/// Read the unscoped pool as it existed for this receipt, plus any holds written during the call.
fn bookings(db: &Connection, event: &ProbeEvent) -> rusqlite::Result<Vec<(i64, Option<f64>)>> {
    let mut query = db.prepare(
        "SELECT id,leg_key,reset_at FROM leg_events WHERE account IS NULL AND combo IS NULL
         AND status IN (402,429) AND source IN ('harness-stderr','provider-response')
         AND ts<=?1",
    )?;
    let rows = query.query_map([event.ts], |row| {
        Ok((row.get(0)?, row.get::<_, String>(1)?, row.get(2)?))
    })?;
    rows.filter_map(|row| match row {
        Ok((id, key, reset)) if same_pool(&event.key, &key) => Some(Ok((id, reset))),
        Ok(_) => None,
        Err(error) => Some(Err(error)),
    })
    .collect()
}

/// Match the routing store's historical Antigravity quota aliases on a canonical receipt key.
fn same_pool(observed: &str, booked: &str) -> bool {
    if observed == booked {
        return true;
    }
    let Some(observed) = observed.strip_prefix("agy:") else {
        return false;
    };
    let Some(booked) = booked
        .strip_prefix("agy:")
        .or_else(|| booked.strip_prefix("agy/"))
    else {
        return false;
    };
    let booked = ["-low", "-medium", "-high", "-xhigh", "-max"]
        .iter()
        .find_map(|suffix| booked.strip_suffix(suffix))
        .unwrap_or(booked);
    match observed {
        "gemini-4-hydrogen" | "gemini-4-argon" => {
            matches!(booked, "gemini-4-hydrogen" | "gemini-4-argon")
        }
        "gemini-4-neon" | "claude-sonnet-5-5" | "claude-opus-5-5" => observed == booked,
        _ => false,
    }
}

/// Retire only evidence that this call can supersede, then append its observed result.
fn publish(db: &Connection, event: &ProbeEvent, before: i64) -> rusqlite::Result<()> {
    let bookings = bookings(db, event)?;
    let explicit = matches!(event.status, 402 | 429)
        && event.reset.is_some()
        && (pg_worker_core::reset::capture(&[], &event.body, None, event.ts).is_some()
            || crate::native_writer::quota::wall_clock_reset(&event.body, event.ts)
                .and_then(|(_, reset)| reset)
                .is_some_and(|reset| reset as f64 > event.ts));
    if event.status == 200 || explicit {
        for (id, _) in bookings.into_iter().filter(|(id, _)| *id < before) {
            db.execute(
                "UPDATE leg_events SET source='recovered-' || source WHERE id=?1",
                [id],
            )?;
        }
    } else if bookings
        .iter()
        .any(|(_, reset)| reset.is_some_and(|at| event.ts < at))
    {
        // A fallback period from the failed probe cannot supersede the provider's window.
        return Ok(());
    }
    db.execute(
        "INSERT INTO leg_events (leg_key,status,body_excerpt,retry_after_s,reset_at,ts,caller,source)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![event.key, event.status, event.body, event.retry, event.reset, event.ts, event.caller, event.source],
    )?;
    Ok(())
}
