//! The limit of the queue lookup: a stalled read is ended at it, and nothing starts after it.
use super::{download_zip, git, output};
use std::fs;
use std::time::{Duration, Instant};

/// A git read that hangs with a child of its own is ended with that child when the time is over.
#[test]
fn a_stalled_git_read_is_ended_with_its_children() {
    let start = Instant::now();
    let until = start + Duration::from_millis(1010);
    // The child holds the output open: the call returns only when the child is gone too.
    git(&["-c", "alias.stall=!sleep 300 & wait", "stall"], until).unwrap_err();
    let taken = start.elapsed();
    assert!(taken >= Duration::from_secs(1), "{taken:?}");
    assert!(taken < Duration::from_secs(30), "{taken:?}");
}

/// After the limit no git read and no GitHub request starts.
#[test]
fn nothing_starts_after_the_deadline() {
    let past = Instant::now();
    let over = "the time for the lookup is over";
    assert_eq!(git(&["version"], past).unwrap_err(), over);
    assert_eq!(output("gh", &["version"], past).unwrap_err(), over);
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("artifact.zip");
    assert_eq!(
        download_zip(&[], past, || fs::File::create(&to)).unwrap_err(),
        over
    );
    assert!(!to.exists());
}

/// Opening the ZIP can exhaust a live budget. The download command must never start in that case.
#[test]
fn no_download_starts_if_opening_the_zip_exhausts_the_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("artifact.zip");
    let started = dir.path().join("download-started");
    let until = Instant::now() + Duration::from_secs(1);
    let result = download_zip(&["touch", started.to_str().unwrap()], until, || {
        let file = fs::File::create(&zip)?;
        std::thread::sleep(until.saturating_duration_since(Instant::now()));
        Ok(file)
    });
    assert!(zip.exists());
    assert!(
        !started.exists(),
        "download started after the ZIP open exhausted the deadline"
    );
    assert_eq!(result.unwrap_err(), "the time for the lookup is over");
}
