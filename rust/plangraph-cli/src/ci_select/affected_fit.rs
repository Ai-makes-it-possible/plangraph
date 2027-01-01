//! Choose the serial affected Rust step or the full archive with its shards for a pull request.
use std::io::Write;
use std::path::Path;

/// Positions in the selection keys of the suites the Rust jobs belong to: rust, rust-worker, rust-spike.
const RUST: std::ops::RangeInclusive<usize> = 2..=4;
/// Position of the PostgreSQL shards, which run the keeper tests the archive profile leaves out.
const POSTGRES: usize = 1;

/// Test programs of the affected plan above which a pull request takes the full archive.
/// The serial step runs one `cargo test` per plan entry and rebuilds the test profile each time.
/// Measured on 2027-01-01 over six runs, the last one cancelled: 11 programs took 8.5 min, 62 took
/// 21.8 min, 188 took at least 31.5 min (a lower bound) and 484 took 51 to 60 min, while the archive
/// path runs the whole workspace in about 25 min. The count is `rust_test_programs`: one per named
/// integration target and per library or binary of a package with unit tests, without the tests a
/// reference lookup adds, so it is a lower bound of the serial plan. The limit is the plan size at
/// which the serial step passes 25 min.
pub(super) const AFFECTED_PROGRAM_LIMIT: usize = 100;

/// Whether a plan with this program count, or no readable count, may run serially.
pub(super) fn plan_fits(count: Result<usize, String>) -> bool {
    match count {
        Ok(programs) => programs <= AFFECTED_PROGRAM_LIMIT,
        Err(reason) => {
            // A notice that cannot be written does not stop the selection.
            let _ = writeln!(
                std::io::stderr(),
                "::notice::The affected Rust plan cannot be counted, the full archive runs: {reason}"
            );
            false
        }
    }
}

/// For a pull request whose Rust plan is wide or unreadable: the widest plan. Every Rust suite and the
/// PostgreSQL shards are selected; the caller clears `affected` and the package list, so the archive
/// covers every package and guard. Returns `None` when the selection stays as it was. Otherwise it
/// returns whether an affected package is one the archive jobs do not run (a standalone crate or a
/// spike), whose steps the jobs then still run from the plan. The count reads the manifests of `tree`.
pub(super) fn widen(
    root: &Path,
    tree: &str,
    event: &str,
    paths: Option<&[String]>,
    selected: &mut [bool; 8],
    affected: bool,
) -> Option<bool> {
    if event != "pull_request" || !affected || !RUST.clone().any(|key| selected[key]) {
        return None;
    }
    let count = paths
        .ok_or_else(|| "the changed paths are unknown".to_string())
        .and_then(|paths| crate::fast_checks::rust_test_programs(root, tree, paths));
    if plan_fits(count) {
        return None;
    }
    for key in RUST {
        selected[key] = true;
    }
    selected[POSTGRES] = true;
    Some(paths.is_none_or(|paths| {
        crate::fast_checks::runs_outside_archive(root, tree, paths).unwrap_or(true)
    }))
}
