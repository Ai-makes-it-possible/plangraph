use super::*;
use std::fs;

/// Registration and storage each have to be usable, with no writes during setup checks.
#[test]
fn notice_readiness_requires_numeric_marks_and_writable_destinations() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let pass = home.join("pass");
    fs::create_dir(&pass).unwrap();
    let settings = home.join("fixture.toml");
    let example = include_str!("../../../../deploy/systemd/owner-web.toml.example");
    fs::write(&settings, format!("pass_dir = \"~/pass\"\n{example}")).unwrap();
    let env = BTreeMap::from([(
        "PLANGRAPH_OWNER_WEB_CONFIG".into(),
        settings.to_string_lossy().into_owned(),
    )]);
    let scan = || check(home, &env);
    let mark = pass.join("overseer.seen");
    for invalid in ["", "-1\n", "text\n", "1 2\n"] {
        fs::write(&mark, invalid).unwrap();
        let (code, rows) = scan();
        assert_eq!(code, 1, "{rows:?}");
        assert!(rows
            .iter()
            .any(|row| row.contains("overseer_role is unknown")));
    }
    fs::write(&mark, "0\n").unwrap();
    if cfg!(target_os = "linux") {
        assert_eq!(scan().0, 1);
    }
    let lock = fs::File::create(pass.join("overseer.lock")).unwrap();
    lock.try_lock().unwrap();
    assert_eq!(scan().0, 0);

    fs::write(pass.join("overseer.events"), "").unwrap();
    for name in [
        "overseer.events.plangraph-lock",
        "owner-web.sent.json.plangraph-lock",
    ] {
        let lock = pass.join(name);
        fs::create_dir(&lock).unwrap();
        let (code, rows) = scan();
        assert_eq!(code, 1, "{name}: {rows:?}");
        fs::remove_dir(&lock).unwrap();
        assert_eq!(scan().0, 0);
        assert!(!lock.exists(), "the check created {name}");
    }
    fs::remove_file(pass.join("overseer.events")).unwrap();
    let original_permissions = fs::metadata(&pass).unwrap().permissions();
    let mut read_only = original_permissions.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&pass, read_only).unwrap();
    let (code, rows) = scan();
    fs::set_permissions(&pass, original_permissions).unwrap();
    // SAFETY: geteuid is a read-only identity query.
    if unsafe { libc::geteuid() } != 0 {
        assert_eq!(code, 1, "{rows:?}");
    }
    assert_eq!(scan().0, 0);
    drop(lock);
    fs::remove_file(pass.join("overseer.lock")).unwrap();
    assert_eq!(fs::read_dir(&pass).unwrap().count(), 1);
    assert_eq!(fs::read_dir(home).unwrap().count(), 2);
}

/// A missing input or listener needs attention; refused settings and failed reads are errors.
#[test]
fn notice_settings_status_distinguishes_missing_and_refused_inputs() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let settings = home.join("fixture.toml");
    let env = BTreeMap::from([(
        "PLANGRAPH_OWNER_WEB_CONFIG".into(),
        settings.to_string_lossy().into_owned(),
    )]);
    let scan = || check(home, &env);
    assert_eq!(scan().0, 1);
    fs::create_dir(&settings).unwrap();
    assert_eq!(scan().0, 2);
    fs::remove_dir(&settings).unwrap();
    fs::write(&settings, "malformed [").unwrap();
    assert_eq!(scan().0, 2);
    let example = include_str!("../../../../deploy/systemd/owner-web.toml.example");
    fs::write(&settings, format!("pass_dir = \"relative\"\n{example}")).unwrap();
    assert_eq!(scan().0, 2);
    fs::write(&settings, example).unwrap();
    assert_eq!(scan().0, 1);
}
