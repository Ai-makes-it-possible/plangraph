use super::*;
use std::time::Instant;

fn output_of(files: usize) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..files {
        fs::write(dir.path().join(format!("file{n}")), b"x").unwrap();
    }
    dir
}

/// The age of a clone's output is read within the entries of one candidate, and a folder
/// that has more goes last instead of being walked to its end.
#[test]
fn the_newest_change_is_read_within_the_entries_of_a_candidate() {
    let dir = output_of(6);
    let mut budget = Budget::new(Instant::now(), &Instant::now);
    assert!(newest_change(dir.path(), &budget).is_some());
    budget.candidate_entries = 3;
    assert!(newest_change(dir.path(), &budget).is_none());
}

/// The same read ends at the time one candidate may take.
#[test]
fn the_newest_change_is_read_within_the_time_of_a_candidate() {
    let dir = output_of(2);
    let mut budget = Budget::new(Instant::now(), &Instant::now);
    budget.candidate_for = Duration::ZERO;
    assert!(newest_change(dir.path(), &budget).is_none());
}

/// A path found first as an ordinary target and later as a stray one is a stray target: the
/// scan of the cache folder must not hide the legacy container found after it.
#[test]
fn a_path_found_twice_is_a_stray_target_when_any_finding_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    let age = std::time::SystemTime::now();
    let first = Candidate::new(path.clone(), path.clone(), age).unwrap();
    let mut second = Candidate::new(path.clone(), path.clone(), age).unwrap();
    second.stray_target = true;
    let mut found = vec![first, second];
    unique(&mut found);
    assert_eq!(found.len(), 1);
    assert!(found[0].stray_target);
}
