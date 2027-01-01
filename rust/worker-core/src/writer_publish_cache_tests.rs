use super::{Cache, FOLDER, KEEP};
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::Path,
    time::{Duration, SystemTime},
};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER: &str = "fedcba9876543210fedcba9876543210fedcba98";
const TOOLCHAIN: &[u8] = b"cargo 1.90.0\nhost: x86_64-unknown-linux-gnu\n";

fn program(folder: &Path, bytes: &[u8]) -> std::path::PathBuf {
    let path = folder.join("built");
    crate::executable_test_support::write_executable(&path, bytes);
    path
}

fn kept(parent: &Path, commit: &str) -> Cache {
    let cache = Cache::new(parent, commit, TOOLCHAIN);
    cache.keep("pg-policy", &program(parent, commit.as_bytes()));
    cache
}

fn bytes(cache: &Cache) -> Option<Vec<u8>> {
    let staged = cache.take("pg-policy", None)?;
    Some(fs::read(&staged).unwrap())
}

/// The identical commit and toolchain give the kept program back, as a private copy.
#[test]
fn the_same_commit_reuses_its_program() {
    let parent = tempfile::tempdir().unwrap();
    let cache = kept(parent.path(), COMMIT);
    assert_eq!(bytes(&cache).as_deref(), Some(COMMIT.as_bytes()));
    let staged = cache.take("pg-policy", None).unwrap();
    assert_eq!(
        fs::metadata(&staged).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

/// A program kept for another commit is never used for this one.
#[test]
fn a_program_of_another_commit_is_not_used() {
    let parent = tempfile::tempdir().unwrap();
    kept(parent.path(), COMMIT);
    assert_eq!(bytes(&Cache::new(parent.path(), OTHER, TOOLCHAIN)), None);
}

/// The toolchain and the target triple are part of the key.
#[test]
fn a_program_of_another_toolchain_is_not_used() {
    let parent = tempfile::tempdir().unwrap();
    kept(parent.path(), COMMIT);
    for other in [
        b"cargo 1.91.0\nhost: x86_64-unknown-linux-gnu\n".as_slice(),
        b"cargo 1.90.0\nhost: aarch64-unknown-linux-gnu\n".as_slice(),
    ] {
        assert_eq!(bytes(&Cache::new(parent.path(), COMMIT, other)), None);
    }
}

/// A file whose bytes changed after it was kept is not used, not even one byte.
#[test]
fn a_swapped_file_is_not_used() {
    let parent = tempfile::tempdir().unwrap();
    let cache = kept(parent.path(), COMMIT);
    let file = cache.dir.join("pg-policy");
    let mut changed = fs::read(&file).unwrap();
    changed[0] ^= 1;
    fs::write(&file, changed).unwrap();
    assert_eq!(bytes(&cache), None);
}

/// A file replaced by a link, a second name for the file, or another user's kind of mode is no entry.
#[test]
fn a_link_a_second_name_or_an_open_mode_is_not_used() {
    let parent = tempfile::tempdir().unwrap();
    let cache = kept(parent.path(), COMMIT);
    let file = cache.dir.join("pg-policy");
    let copy = parent.path().join("elsewhere");
    fs::write(&copy, COMMIT).unwrap();

    fs::hard_link(&file, cache.dir.join("second-name")).unwrap();
    assert_eq!(bytes(&cache), None, "second name");
    fs::remove_file(cache.dir.join("second-name")).unwrap();
    assert!(bytes(&cache).is_some());

    crate::executable_test_support::write_executable_with_mode(&file, COMMIT, 0o755);
    assert_eq!(bytes(&cache), None, "open mode");
    crate::executable_test_support::write_executable_with_mode(&file, COMMIT, 0o700);
    assert!(bytes(&cache).is_some());

    fs::remove_file(&file).unwrap();
    symlink(&copy, &file).unwrap();
    assert_eq!(bytes(&cache), None, "link");
}

/// A folder another user could enter, or a link in place of a folder, holds no entry.
#[test]
fn an_open_or_linked_folder_is_not_used() {
    let parent = tempfile::tempdir().unwrap();
    let cache = kept(parent.path(), COMMIT);
    for folder in [&cache.dir, &cache.root] {
        fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(bytes(&cache), None, "{folder:?}");
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(bytes(&cache).is_some());
    }
    let moved = parent.path().join("moved");
    fs::rename(&cache.dir, &moved).unwrap();
    symlink(&moved, &cache.dir).unwrap();
    assert_eq!(bytes(&cache), None, "linked folder");
}

/// The digest beside the file is needed: a file with none is no entry.
#[test]
fn a_file_without_its_digest_is_not_used() {
    let parent = tempfile::tempdir().unwrap();
    let cache = kept(parent.path(), COMMIT);
    fs::remove_file(cache.dir.join("pg-policy.sha256")).unwrap();
    assert_eq!(bytes(&cache), None);
}

/// Only the last `KEEP` commits stay, and an entry unused for two weeks goes whatever the number.
#[test]
fn entries_are_removed_by_number_and_by_age() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join(FOLDER);
    let age = |days: u64, name: &str| {
        let folder = fs::File::open(root.join(name)).unwrap();
        folder
            .set_modified(SystemTime::now() - Duration::from_secs(days * 86_400))
            .unwrap();
    };
    let commits: Vec<String> = (0..9).map(|n| format!("{n:0>40}")).collect();
    let mut names = Vec::new();
    for (n, commit) in commits.iter().enumerate() {
        let cache = kept(parent.path(), commit);
        let name = cache.dir.file_name().unwrap().to_str().unwrap().to_owned();
        age(9 - n as u64, &name);
        names.push(name);
    }
    let last = kept(parent.path(), "ffffffffffffffffffffffffffffffffffffffff");
    let mut left: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left.len(), KEEP, "{left:?}");
    assert!(left.contains(&last.dir.file_name().unwrap().to_str().unwrap().to_owned()));
    // The newest of the older ones stay, the oldest are gone.
    assert!(left.contains(names.last().unwrap()));
    assert!(!left.contains(&names[0]));
}

/// An entry unused for three weeks is removed although the number would allow it.
#[test]
fn an_entry_unused_for_two_weeks_is_removed() {
    let parent = tempfile::tempdir().unwrap();
    let old = kept(parent.path(), COMMIT);
    let recent = kept(parent.path(), OTHER);
    fs::File::open(&old.dir)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(21 * 86_400))
        .unwrap();
    kept(parent.path(), "1111111111111111111111111111111111111111");
    assert!(!old.dir.exists());
    assert!(recent.dir.exists());
}

/// An entry unused for more than two weeks is not reused, though nothing has pruned it yet.
#[test]
fn a_reuse_of_an_entry_older_than_two_weeks_is_refused() {
    let parent = tempfile::tempdir().unwrap();
    let old = kept(parent.path(), COMMIT);
    fs::File::open(&old.dir)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(15 * 86_400))
        .unwrap();
    assert_eq!(bytes(&old), None);
}

/// An entry that `KEEP` newer ones have passed is not reused either.
#[test]
fn a_reuse_of_an_entry_beyond_the_number_is_refused() {
    let parent = tempfile::tempdir().unwrap();
    let old = kept(parent.path(), COMMIT);
    fs::File::open(&old.dir)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3_600))
        .unwrap();
    let root = parent.path().join(FOLDER);
    for n in 0..KEEP {
        let dir = root.join(format!("{n:0>40}-0000000000000000"));
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert_eq!(bytes(&old), None);
}

/// A root that is a link is never listed or emptied: the folders it leads to stay.
#[test]
fn a_linked_root_removes_nothing() {
    let parent = tempfile::tempdir().unwrap();
    let elsewhere = parent.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o700)).unwrap();
    let old = elsewhere.join(format!("{COMMIT}-0000000000000000"));
    fs::create_dir(&old).unwrap();
    fs::set_permissions(&old, fs::Permissions::from_mode(0o700)).unwrap();
    fs::File::open(&old)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(40 * 86_400))
        .unwrap();
    symlink(&elsewhere, parent.path().join(FOLDER)).unwrap();
    kept(parent.path(), OTHER);
    assert!(old.exists());
}

/// Only folders named like an entry are removed; a private folder of another name stays.
#[test]
fn a_folder_that_is_no_entry_is_not_removed() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join(FOLDER);
    kept(parent.path(), COMMIT);
    let other = root.join("notes");
    fs::create_dir(&other).unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o700)).unwrap();
    fs::File::open(&other)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(40 * 86_400))
        .unwrap();
    kept(parent.path(), OTHER);
    assert!(other.exists());
}

/// A reuse of a warm key removes what is past the age, as a build does.
#[test]
fn a_reuse_removes_the_entries_past_the_age() {
    let parent = tempfile::tempdir().unwrap();
    let old = kept(parent.path(), COMMIT);
    let warm = kept(parent.path(), OTHER);
    fs::File::open(&old.dir)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(21 * 86_400))
        .unwrap();
    assert!(bytes(&warm).is_some());
    assert!(!old.dir.exists());
}
