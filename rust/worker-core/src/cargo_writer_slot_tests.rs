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
    // Another spelling of the own path (trailing slash, `..`) is kept as the own spelling.
    for spelling in ["/drive-b/pool/run/", "/drive-b/pool/x/../run"] {
        let kept = ambient_kept(Some(OsStr::new(spelling)), true, &own);
        assert_eq!(kept, Some(own[0].as_os_str()), "{spelling}");
    }
}
