use super::*;
use std::process::{Command, Stdio};

fn checkout() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let repo = fs::canonicalize(folder.path()).unwrap().join("repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    let keep = repo.parent().unwrap().join("keep");
    (folder, repo, keep)
}

fn lock_of_age(repo: &Path, age: Duration) -> PathBuf {
    let lock = repo.join(".git/index.lock");
    fs::write(&lock, []).unwrap();
    let modified = SystemTime::now() - age;
    fs::File::open(&lock)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    lock
}

fn run(repo: &Path, keep: &Path) -> io::Result<Option<(PathBuf, Duration, PathBuf)>> {
    move_aside(
        repo,
        &repo.join(".git"),
        Path::new("/proc"),
        keep,
        SystemTime::now(),
    )
}

/// An empty lock of 11 minutes without a holder goes to a dated name outside the git folder.
#[test]
fn a_dead_lock_of_eleven_minutes_is_moved_aside() {
    let (_folder, repo, keep) = checkout();
    let lock = lock_of_age(&repo, Duration::from_secs(660));
    let (from, age, to) = run(&repo, &keep).unwrap().unwrap();
    assert_eq!(from, lock);
    assert!(age.as_secs() >= 660);
    assert!(!lock.exists() && to.exists() && to.starts_with(&keep));
    let name = to.file_name().unwrap().to_str().unwrap();
    assert!(
        name.starts_with("index.lock.20") && name.ends_with('Z'),
        "{name}"
    );
}

/// No lock is no work.
#[test]
fn no_lock_moves_nothing() {
    let (_folder, repo, keep) = checkout();
    assert!(run(&repo, &keep).unwrap().is_none());
    assert!(!keep.exists());
}

/// A lock of nine minutes may be a command that is just ending: refused, in place.
#[test]
fn a_lock_of_nine_minutes_is_refused() {
    let (_folder, repo, keep) = checkout();
    let lock = lock_of_age(&repo, Duration::from_secs(540));
    let error = run(&repo, &keep).unwrap_err().to_string();
    assert!(
        error.contains("only 5") && error.contains("left in place"),
        "{error}"
    );
    assert!(lock.exists());
}

/// A living process with the lock open keeps it.
#[test]
fn a_lock_with_a_living_holder_is_refused() {
    let (_folder, repo, keep) = checkout();
    let lock = lock_of_age(&repo, Duration::from_secs(3600));
    let mut holder = Command::new("sh")
        .arg("-c")
        .arg("exec 3< \"$0\"; sleep 30")
        .arg(&lock)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let result = run(&repo, &keep);
    let _ = holder.kill();
    let _ = holder.wait();
    let error = result.unwrap_err().to_string();
    assert!(error.contains("is held by process"), "{error}");
    assert!(lock.exists());
}

/// A process list that cannot be read refuses as well.
#[test]
fn an_unreadable_process_list_is_refused() {
    let (_folder, repo, keep) = checkout();
    let lock = lock_of_age(&repo, Duration::from_secs(3600));
    let error = move_aside(
        &repo,
        &repo.join(".git"),
        &repo.join("no-proc"),
        &keep,
        SystemTime::now(),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("process list unreadable"), "{error}");
    assert!(lock.exists());
}
