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
    // The same path spelled with a trailing slash is the same path.
    let slash = OsStr::new("/drive-b/pool/run/");
    assert_eq!(ambient_kept(Some(slash), true, &own), Some(slash));
}
