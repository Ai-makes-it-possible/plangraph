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
