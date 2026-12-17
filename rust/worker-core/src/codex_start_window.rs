//! Reserve a bounded start slot for the host's unattended Codex writers.
use crate::{
    lockfile::lock_with_retry,
    run::record_io::{atomic_write_private, ensure_private_dir},
};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
    time::Duration,
};

const START_SPACING: f64 = 45.0;
const MAX_DELAY: f64 = 2.0 * START_SPACING;

/// Reserve a start under the shared host lock and return the delay in seconds.
pub fn reserve(state: &Path, now: f64, loaded: bool) -> io::Result<f64> {
    if !now.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid start time",
        ));
    }
    ensure_private_dir(state)?;
    let stamp = state.join("last-codex-writer-start");
    let _lock = lock_with_retry(
        &stamp.with_extension("lock"),
        Duration::from_secs(3),
        &mut rand::rng(),
    )
    .map_err(io::Error::other)?;
    let mut data = String::new();
    match File::open(&stamp).and_then(|file| file.take(128).read_to_string(&mut data)) {
        Ok(_) => {}
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidData
            ) =>
        {
            data.clear();
        }
        Err(error) => return Err(error),
    }
    let latest = now + MAX_DELAY;
    let previous = data
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|stamp| stamp.is_finite() && *stamp <= latest)
        .unwrap_or(now - START_SPACING);
    let spacing = if loaded { START_SPACING } else { 0.0 };
    let start = (previous + spacing).clamp(now, latest);
    atomic_write_private(&stamp, start.to_string().as_bytes())?;
    Ok(start - now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_stamps_and_concurrent_reservations_cannot_exceed_the_start_window() {
        let state = tempfile::tempdir().unwrap();
        let stamp = state.path().join("last-codex-writer-start");
        for invalid in ["NaN", "inf", "99999999999"] {
            std::fs::write(&stamp, invalid).unwrap();
            assert_eq!(reserve(state.path(), 100.0, true).unwrap(), 0.0);
        }
        for delay in [45.0, 90.0, 90.0, 90.0] {
            assert_eq!(reserve(state.path(), 100.0, true).unwrap(), delay);
        }
    }
}
