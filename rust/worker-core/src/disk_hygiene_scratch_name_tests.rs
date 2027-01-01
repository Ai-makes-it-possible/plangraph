//! Generated temporary folders of test runs left behind in the scratch tree.
use super::{generated_tempdir, scratch_age};
use crate::disk_hygiene::HYGIENE_IDLE;
use std::fs;

#[test]
fn generated_test_folders_are_scratch_after_a_day_and_a_checkout_is_not() {
    let root = tempfile::tempdir().unwrap();
    for name in [".tmpAb12Cd", "tmpAb12Cd34"] {
        let dir = root.path().join(name);
        fs::create_dir(&dir).unwrap();
        assert!(generated_tempdir(name, &dir), "{name}");
        assert_eq!(scratch_age(&dir), Some(HYGIENE_IDLE), "{name}");
    }
    for name in [
        ".tmpAb12C",
        ".tmpAb12Cd3",
        "tmpAb12Cd3",
        "tmp-Ab12Cd34",
        "mytmpAb12Cd",
    ] {
        let dir = root.path().join(name);
        fs::create_dir(&dir).unwrap();
        assert!(!generated_tempdir(name, &dir), "{name}");
    }
    let checkout = root.path().join(".tmpZz99Yy");
    fs::create_dir_all(checkout.join(".git")).unwrap();
    assert!(!generated_tempdir(".tmpZz99Yy", &checkout));
    assert_eq!(scratch_age(&checkout), None);
}

/// A leftover of the current user is a candidate; the same folder seen as another user's is kept.
#[test]
fn a_leftover_of_another_user_is_kept_and_one_of_ours_is_a_candidate() {
    let root = tempfile::tempdir().unwrap();
    let leftover = root.path().join(".tmpAb12Cd");
    fs::create_dir(&leftover).unwrap();
    let now = std::time::SystemTime::now();
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let mut run = |uid: u32| {
        let mut report = crate::disk_hygiene::HygieneReport::new(std::time::Duration::ZERO, false);
        let mut found = vec![];
        super::legacy_scratch_for(
            uid,
            root.path(),
            &[],
            &mut report,
            &mut found,
            &mut || true,
            now,
        )
        .unwrap();
        (
            found.len(),
            report.kept.iter().map(|row| row.reason).collect::<Vec<_>>(),
        )
    };
    assert_eq!(run(uid), (1, vec![]));
    assert_eq!(run(uid + 1), (0, vec!["foreign_owner"]));
}
