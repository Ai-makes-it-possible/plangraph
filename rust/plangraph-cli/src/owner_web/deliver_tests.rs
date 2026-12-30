use super::*;
use crate::pass::folder;
use std::fs;

/// Only the listener can establish registration, including after a wait releases its lock.
#[test]
fn an_unknown_overseer_cannot_be_registered_by_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let example = include_str!("../../../../deploy/systemd/owner-web.toml.example");
    let config_file = dir.path().join("owner-web.toml");
    fs::write(&config_file, example).unwrap();
    let mut config = Config::read_settings(&config_file, dir.path()).unwrap();
    config.pass_dir = Some(dir.path().to_owned());
    let delivery = Delivery::new(&config).unwrap();
    let role = config.overseer_role.as_str();
    let append = || delivery.append_overseer("fixture answer", Utc::now());
    let events = delivery.folder.file(role, "events");
    let mark = delivery.folder.file(role, "seen");
    assert!(append().is_err());
    assert!(!events.exists());

    let lock_path = delivery.folder.file(role, "lock");
    let lock = fs::File::create(&lock_path).unwrap();
    lock.try_lock_shared().unwrap();
    fs::write(&mark, "\n").unwrap();
    assert!(append().is_err());
    assert!(!events.exists());
    lock.unlock().unwrap();
    lock.try_lock().unwrap();
    if cfg!(target_os = "linux") {
        assert_eq!(append().unwrap(), 1);
        assert_eq!(append().unwrap(), 1);
    }
    drop(lock);
    assert!(lock_path.is_file());
    assert!(append().is_err());

    fs::write(&mark, "0\n").unwrap();
    if cfg!(target_os = "linux") {
        assert!(append().is_err());
    }
    let lock = fs::File::open(&lock_path).unwrap();
    lock.try_lock().unwrap();
    assert_eq!(append().unwrap(), 1);
    assert_eq!(append().unwrap(), 1);
    assert_eq!(folder::lines(&events).unwrap().len(), 1);
}
