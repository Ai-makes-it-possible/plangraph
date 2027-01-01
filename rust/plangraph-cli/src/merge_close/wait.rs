//! How long the reconcile pass waits for the merge index refresh: as long as the last refreshes
//! took, inside the unit's time, and a pending pass fails the unit only when it waited to the limit.
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

/// The longest wait: the continuation window, which keeps the scan readable inside the index age.
pub(super) const CEILING: Duration = Duration::from_secs(super::CONTINUE_WINDOW_SECS);
/// Recent refresh durations that shape the wait.
const KEEP: usize = 5;

/// The wait for a refresh: one and a half times the longest recent duration plus a margin, never
/// less than the default wait and never more than the ceiling. Without history, the scheduled wait.
pub(super) fn derived(history: &[u64]) -> Duration {
    match history.iter().max() {
        None => super::SCHEDULED_REFRESH_WAIT,
        Some(longest) => Duration::from_secs(longest.saturating_mul(3) / 2 + 10)
            .clamp(super::REFRESH_TIMEOUT, CEILING),
    }
}

/// Whether a pending pass counts toward the failure limit: a refresh still unfinished after the
/// longest wait makes no progress; one that outlasted a shorter wait only teaches the next wait.
pub(super) fn stalled(fixed: bool, wait: Duration) -> bool {
    fixed || wait >= CEILING
}

/// The file of recent durations beside the skip counter.
pub(super) fn history_file(counter: Option<&Path>) -> Option<PathBuf> {
    counter.map(|path| path.with_file_name("refresh-seconds"))
}

pub(super) fn read(file: Option<&Path>) -> Vec<u64> {
    file.and_then(|path| fs::read_to_string(path).ok())
        .map(|text| {
            text.split_whitespace()
                .filter_map(|n| n.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Remember one duration. A pass that was pending records what it waited plus a margin, so the next
/// wait is longer.
pub(super) fn record(file: Option<&Path>, seconds: u64) {
    let Some(path) = file else { return };
    let mut all = read(Some(path));
    all.push(seconds);
    let from = all.len().saturating_sub(KEEP);
    let text = all[from..]
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    let _ = pg_worker_core::run::record_io::atomic_write_private(path, text.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A refresh of 110 s, as the journal shows, must finish inside the wait of a fresh unit and of
    /// one that has seen only shorter refreshes after a first pending pass.
    #[test]
    fn a_refresh_of_110_seconds_finishes_inside_the_wait() {
        assert!(derived(&[]) >= Duration::from_secs(110));
        assert!(derived(&[97, 103, 110]) >= Duration::from_secs(110));
        assert!(derived(&[95 + 30]) >= Duration::from_secs(110));
    }

    #[test]
    fn the_wait_stays_inside_the_unit_time() {
        for history in [vec![], vec![1], vec![110], vec![10_000]] {
            let wait = derived(&history);
            assert!(wait >= super::super::REFRESH_TIMEOUT, "{history:?}");
            assert!(wait <= CEILING, "{history:?}");
            assert!(wait < Duration::from_secs(420), "{history:?}");
        }
    }

    /// Three skips behind a normal long refresh do not fail the unit; a refresh that is still
    /// pending after the longest wait does.
    #[test]
    fn only_a_refresh_that_outlasts_the_longest_wait_counts() {
        assert!(!stalled(false, Duration::from_secs(95)));
        assert!(!stalled(false, Duration::from_secs(175)));
        assert!(stalled(false, CEILING));
        assert!(stalled(true, Duration::from_secs(0)));
    }

    #[test]
    fn durations_are_kept_newest_last_and_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let file = history_file(Some(&dir.path().join("skipped-passes")));
        for seconds in 1..=8 {
            record(file.as_deref(), seconds);
        }
        assert_eq!(read(file.as_deref()), vec![4, 5, 6, 7, 8]);
        assert!(read(None).is_empty());
    }
}
