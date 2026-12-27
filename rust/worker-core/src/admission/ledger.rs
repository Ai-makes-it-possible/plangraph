//! Commit a placement reservation under the existing fleet lockfile primitive.
use super::{decide, reading::MAX_AGE_S, Choice, Request, Reservation, RunClass};
use crate::{
    lockfile,
    run::record_io::{atomic_write_private, ensure_private_dir},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path, time::Duration};

#[derive(Deserialize, Serialize)]
struct Committed {
    reservation: Reservation,
}

/// Read the last atomically saved ledger, or an empty one on the first start.
fn entries(path: &Path) -> io::Result<BTreeMap<String, Committed>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(error),
    }
}

/// Consider outstanding reservations during a preview without writing or taking a lock.
pub fn preview(state: &Path, request: &mut Request) -> io::Result<Choice> {
    let original = request.reservations.len();
    request.reservations.extend(
        entries(&state.join("admission-ledger.json"))?
            .into_values()
            .map(|row| row.reservation),
    );
    let choice = decide(request).map_err(io::Error::other);
    request.reservations.truncate(original);
    choice
}

/// Release a promise when its caller confirms it did not start a run.
pub fn release(state: &Path, run_id: &str) -> io::Result<()> {
    let _lock = lockfile::lock_private(&state.join("admission.lock"), Duration::from_secs(2))
        .map_err(io::Error::other)?;
    let path = state.join("admission-ledger.json");
    let mut entries = entries(&path)?;
    if entries.remove(run_id).is_some() {
        atomic_write_private(&path, &serde_json::to_vec(&entries)?)?;
    }
    Ok(())
}

/// Evaluate and reserve while holding the fleet ledger lock. Queued work takes no place.
/// Read the clock after acquiring the lock, so concurrent callers serialize in clock order.
pub fn reserve(
    state: &Path,
    run_id: &str,
    mut request: Request,
    now: impl FnOnce() -> io::Result<u64>,
) -> io::Result<Choice> {
    if !crate::run::record::valid_run_id(run_id) {
        return Err(io::Error::other("invalid placement run id"));
    }
    ensure_private_dir(state)?;
    let _lock = lockfile::lock_private(&state.join("admission.lock"), Duration::from_secs(2))
        .map_err(io::Error::other)?;
    request.now = now()?;
    let path = state.join("admission-ledger.json");
    let mut entries = entries(&path)?;
    if entries
        .values()
        .any(|row| row.reservation.created_at > request.now)
    {
        return Err(io::Error::other("placement ledger clock moved backward"));
    }
    entries.retain(|_, row| request.now - row.reservation.created_at < MAX_AGE_S);
    // A retried ID can still be admitted on its reserved host, but cannot open a second start.
    if let Some(row) = entries.get(run_id) {
        for reading in &mut request.hosts {
            reading.placement_open &= reading.host == row.reservation.host;
        }
    }
    request.reservations.extend(
        entries
            .iter()
            .filter(|(id, _)| id.as_str() != run_id)
            .map(|(_, row)| row.reservation.clone()),
    );
    let choice = decide(&request).map_err(io::Error::other)?;
    if let Some(host) = &choice.host {
        let reading = request
            .hosts
            .iter()
            .find(|reading| &reading.host == host)
            .ok_or_else(|| io::Error::other("placement host has no reading"))?;
        if let std::collections::btree_map::Entry::Vacant(entry) = entries.entry(run_id.into()) {
            entry.insert(Committed {
                reservation: Reservation {
                    host: host.clone(),
                    created_at: request.now,
                    demand: request.demand_on(reading),
                    writer: request.class == RunClass::Writer,
                    rss_mb: 0,
                },
            });
            atomic_write_private(&path, &serde_json::to_vec(&entries)?)?;
        }
    }
    Ok(choice)
}
