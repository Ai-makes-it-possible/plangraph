use super::*;
use std::fs;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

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

    let events = pass.join("overseer.events");
    let public = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&events)
        .unwrap();
    // Ensure the fixture exposes a group or other bit even under a restrictive umask.
    public
        .set_permissions(fs::Permissions::from_mode(0o644))
        .unwrap();
    assert_eq!(
        scan(),
        (
            1,
            vec![
                "pg-owner-web pass_dir has no waiting or previously seen role".into(),
                "pg-owner-web overseer_role has no writable notice destination in pass_dir".into(),
            ]
        )
    );
    assert_eq!(public.metadata().unwrap().mode() & 0o777, 0o644);
    assert_eq!(public.metadata().unwrap().len(), 0);
    public
        .set_permissions(fs::Permissions::from_mode(0o600))
        .unwrap();
    assert_eq!(scan().0, 0);
    fs::remove_file(&events).unwrap();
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

/// The setup check resolves the notice state from its captured environment, not the process's.
#[test]
fn settings_resolve_the_state_from_the_captured_environment() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("elsewhere");
    let settings = home.path().join("fixture.toml");
    let example = include_str!("../../../../deploy/systemd/owner-web.toml.example");
    fs::write(&settings, example).unwrap();
    let env = BTreeMap::from([("XDG_STATE_HOME".to_owned(), state.display().to_string())]);
    let config = Config::read_settings_in(&settings, home.path(), &env).unwrap();
    assert!(config.notice_cutoff.starts_with(state.join("plangraph")));
    assert_eq!(config.default_pass_dir, state.join("plangraph/pass"));
}
