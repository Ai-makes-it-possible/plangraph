use super::*;
use crate::cargo_cache::try_exclusive_lease;
use std::sync::Mutex;

const SLICE: Duration = Duration::from_millis(50);

fn target(root: &Path) -> std::path::PathBuf {
    root.join("cargo-target")
}

fn line_folder(root: &Path) -> std::path::PathBuf {
    root.join(".plangraph-cargo-line")
}

/// Places are given when `join` returns, so waiters that joined in turn are served in turn however
/// their threads are scheduled, round after round.
#[test]
fn waiters_get_their_turn_in_the_order_they_joined() {
    let root = tempfile::tempdir().unwrap();
    let target = target(root.path());
    for round in 0..8 {
        let mut first = Turn::join(&target);
        assert!(first.ready());
        let turns: Vec<Turn> = (0..5).map(|_| Turn::join(&target)).collect();
        let order = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for (name, mut turn) in turns.into_iter().enumerate().rev() {
                let order = &order;
                scope.spawn(move || {
                    while !turn.wait(SLICE) {}
                    order.lock().unwrap().push(name);
                    std::thread::sleep(Duration::from_millis(20));
                });
            }
            std::thread::sleep(Duration::from_millis(100));
            drop(first);
        });
        assert_eq!(*order.lock().unwrap(), [0, 1, 2, 3, 4], "round {round}");
    }
}

/// One inode keeps one line, whichever way the parent folder is spelled.
#[test]
fn a_link_to_the_folder_joins_the_same_line() {
    let root = tempfile::tempdir().unwrap();
    let real = root.path().join("real");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, root.path().join("link")).unwrap();
    let mut first = Turn::join(&real.join("cargo-target"));
    assert!(first.ready());
    let mut second = Turn::join(&root.path().join("link").join("cargo-target"));
    assert!(!second.wait(Duration::from_millis(200)));
    drop(first);
    assert!(second.wait(Duration::from_secs(5)));
}

/// A waiter that gave up hands its place on at once, and leaves nothing behind.
#[test]
fn a_waiter_that_left_does_not_hold_the_line() {
    let root = tempfile::tempdir().unwrap();
    let target = target(root.path());
    let mut first = Turn::join(&target);
    assert!(first.ready());
    let gone = Turn::join(&target);
    let mut last = Turn::join(&target);
    drop(gone);
    assert!(!last.wait(Duration::from_millis(200)));
    drop(first);
    assert!(last.wait(Duration::from_secs(5)));
    drop(last);
    let left = std::fs::read_dir(line_folder(root.path())).unwrap().count();
    assert_eq!(left, 0, "no ticket or line folder stays");
}

/// The line of `T` is not the lease file of the valid sibling target `T.line`.
#[test]
fn the_line_of_a_target_is_not_the_lease_of_a_sibling_target() {
    let root = tempfile::tempdir().unwrap();
    let target = target(root.path());
    let sibling = root.path().join("cargo-target.line");
    let _first = Turn::join(&target);
    let mut second = Turn::join(&target);
    assert!(!second.wait(SLICE));
    let lease = try_exclusive_lease(&sibling).unwrap();
    assert!(lease.is_some(), "the sibling's lease is free");
    drop(lease);
    let held = try_exclusive_lease(&target).unwrap();
    assert!(held.is_some(), "the target's own lease is free");
}

/// A line folder that is a link to someone else's folder is not followed: the waiter is unordered
/// and nothing is written through the link.
#[test]
fn a_redirected_line_folder_is_not_followed() {
    let root = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), line_folder(root.path())).unwrap();
    let mut turn = Turn::join(&target(root.path()));
    assert!(turn.ready(), "without a line every waiter is ready");
    assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 0);
}

/// A ticket whose owner is gone, or that is no regular file, never holds the line back, and
/// looking at it does not block.
#[test]
fn a_dead_ticket_and_a_pipe_do_not_hold_the_line_back() {
    let root = tempfile::tempdir().unwrap();
    let target = target(root.path());
    let mut first = Turn::join(&target);
    assert!(first.ready());
    let folder = std::fs::read_dir(line_folder(root.path()))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut second = Turn::join(&target);
    assert!(!second.ready());
    // Tickets that come before the waiter's own: one with no live owner, one that is a pipe.
    std::fs::write(folder.join(format!("{:020}-1", 0)), b"").unwrap();
    let pipe =
        std::ffi::CString::new(folder.join(format!("{:020}-2", 0)).to_str().unwrap()).unwrap();
    // SAFETY: the name is a valid NUL-ended path for the call.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    drop(first);
    assert!(second.wait(Duration::from_secs(5)));
}
