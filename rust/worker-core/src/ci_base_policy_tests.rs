//! The limit of the queue lookup: a stalled read is ended at it, and nothing starts after it.
use super::{download_zip, gh, git};
use std::time::{Duration, Instant};

/// A git read that hangs with a child of its own is ended with that child when the time is over.
#[test]
fn a_stalled_git_read_is_ended_with_its_children() {
    let start = Instant::now();
    let until = Some(start + Duration::from_secs(1));
    // The child holds the output open: the call returns only when the child is gone too.
    git(&["-c", "alias.stall=!sleep 300 & wait", "stall"], until).unwrap_err();
    let taken = start.elapsed();
    assert!(taken >= Duration::from_secs(1), "{taken:?}");
    assert!(taken < Duration::from_secs(30), "{taken:?}");
}

/// After the limit no git read and no GitHub request starts.
#[test]
fn nothing_starts_after_the_deadline() {
    let past = Some(Instant::now());
    let over = "the time for the lookup is over";
    assert_eq!(git(&["version"], past).unwrap_err(), over);
    assert_eq!(gh(&["version"], past).unwrap_err(), over);
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("artifact.zip");
    assert_eq!(download_zip("31", &to, past).unwrap_err(), over);
    assert!(!to.exists());
}
