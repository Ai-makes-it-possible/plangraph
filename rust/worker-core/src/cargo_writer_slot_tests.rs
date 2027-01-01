use super::*;

#[test]
fn a_mounted_placement_drops_an_ambient_target_of_another_drive() {
    let own = [PathBuf::from("/drive-b/pool/run")];
    let ambient = OsStr::new("/drive-a/target");
    assert_eq!(ambient_kept(Some(ambient), true, &own), None);
    assert_eq!(ambient_kept(Some(ambient), false, &own), Some(ambient));
    let inside = OsStr::new("/drive-b/pool/run");
    assert_eq!(ambient_kept(Some(inside), true, &own), Some(inside));
    assert_eq!(ambient_kept(None, true, &own), None);
    // A missing path is compared by its normalized spelling: a trailing slash is the same path.
    let slash = OsStr::new("/drive-b/pool/run/");
    assert_eq!(
        ambient_kept(Some(slash), true, &own),
        Some(own[0].as_os_str())
    );
}

#[test]
fn another_spelling_of_the_own_path_is_kept_as_the_own_path() {
    let tmp = tempfile::tempdir().unwrap();
    let pool = tmp.path().join("pool");
    fs::create_dir_all(pool.join("run")).unwrap();
    fs::create_dir_all(pool.join("x")).unwrap();
    let own = [pool.join("run")];
    let dotted = pool.join("x/../run");
    let dotted = dotted.as_os_str();
    assert_eq!(
        ambient_kept(Some(dotted), true, &own),
        Some(own[0].as_os_str())
    );
    let other = pool.join("x");
    assert_eq!(ambient_kept(Some(other.as_os_str()), true, &own), None);
}
