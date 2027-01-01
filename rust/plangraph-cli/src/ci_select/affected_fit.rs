//! Choose the serial affected Rust step or the archive with its three shards for a pull request.
use std::path::Path;

/// Position of the Rust suite in the selection keys.
const RUST: usize = 2;

/// Test programs of the affected plan above which a pull request takes the archive and its shards.
/// The serial step runs one `cargo test` per plan entry and rebuilds the test profile each time.
/// Measured on 2027-01-01 over six finished runs: 11 programs took 8.5 min, 62 took 21.8 min,
/// 188 took at least 31.5 min and 484 took 51 to 60 min, while the archive path runs the whole
/// workspace in about 25 min. The limit is the plan size at which the serial step passes 25 min.
pub(super) const AFFECTED_PROGRAM_LIMIT: usize = 100;

/// Whether a plan with this program count, or no readable count, may run serially.
pub(super) fn plan_fits(count: Result<usize, String>) -> bool {
    match count {
        Ok(programs) => programs <= AFFECTED_PROGRAM_LIMIT,
        Err(reason) => {
            eprintln!(
                "::notice::The affected Rust plan cannot be counted, the archive runs: {reason}"
            );
            false
        }
    }
}

/// `affected` for the job outputs: cleared when the Rust suite is selected and its plan is wide or unreadable.
pub(super) fn keeps_affected(
    root: &Path,
    paths: Option<&[String]>,
    selected: [bool; 8],
    affected: bool,
) -> bool {
    if !affected || !selected[RUST] {
        return affected;
    }
    let count = paths
        .ok_or_else(|| "the changed paths are unknown".to_string())
        .and_then(|paths| crate::fast_checks::rust_test_programs(root, paths));
    plan_fits(count)
}
