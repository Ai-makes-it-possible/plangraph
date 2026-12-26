use super::*;

const ENTRY: &str = "enabled\ninterpreter /init\nflags: PF\noffset 0\nmagic 4d5a\n";

/// Full setup finds the component under its explicit CLI name.
#[test]
fn wsl_interop_is_declared_in_the_deployment_manifest() {
    use crate::deploy_manifest::{setup::SetupKind, Manifest};
    let manifest = Manifest::parse(include_str!("../../../../deploy/manifest.toml")).unwrap();
    let component = manifest.setup_component(COMPONENT).unwrap();
    assert!(matches!(component.kind, SetupKind::WslInterop {}));
}

/// Check a real directory fixture for absence, drift, good and unreadable states.
#[test]
fn wsl_interop_checks_the_live_entry() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(inspect(dir.path()), Status::Missing);
    let check = || report(true, false, dir.path(), dir.path(), Mode::Check, true);
    assert_eq!(check(), (1, vec!["wsl-interop missing".into()]));
    let entry = dir.path().join("WSLInterop");
    for wrong in [
        ENTRY.replace("enabled", "disabled"),
        ENTRY.replace("/init", "/wrong"),
        ENTRY.replace("PF", "P"),
        ENTRY.replace("offset 0", "offset 1"),
        ENTRY.replace("4d5a", "5a4d"),
        format!("{ENTRY}mask ffff00\n"),
    ] {
        fs::write(&entry, wrong).unwrap();
        assert_eq!(inspect(dir.path()), Status::Wrong);
        assert_eq!(check(), (1, vec!["wsl-interop wrong".into()]));
    }
    fs::write(&entry, ENTRY).unwrap();
    assert_eq!(inspect(dir.path()), Status::Good);
    fs::create_dir(dir.path().join("status")).unwrap();
    assert_eq!(inspect(dir.path()), Status::Unreadable);
    assert_eq!(check(), (2, vec!["wsl-interop unreadable".into()]));
}

/// Only a root apply writes the persistent rule and the kernel registration.
#[test]
fn wsl_interop_apply_persists_and_registers_only_as_root() {
    let dir = tempfile::tempdir().unwrap();
    let proc = dir.path().join("proc");
    let config = dir.path().join("config");
    fs::create_dir(&proc).unwrap();
    fs::write(proc.join("register"), "").unwrap();
    let run = |wsl, root, mode| report(wsl, root, &proc, &config, mode, true);
    assert_eq!(run(false, true, Mode::Apply).1[0], "wsl-interop not needed");
    assert_eq!(run(true, false, Mode::Check).0, 1);
    assert_eq!(run(true, false, Mode::Apply).0, 1);
    assert!(run(true, false, Mode::Apply).1[0].contains(REPAIR));
    assert_eq!(run(true, true, Mode::DryRun).0, 0);
    let (code, rows) = report(true, true, &proc, &config, Mode::Apply, false);
    assert_eq!(code, 0);
    assert!(rows[0].contains(REPAIR));
    assert!(!config.exists());
    assert!(fs::read(proc.join("register")).unwrap().is_empty());
    // An ordinary fixture file cannot update itself from a write to register.
    assert_eq!(run(true, true, Mode::Apply).0, 2);
    assert_eq!(
        fs::read_to_string(config.join("WSLInterop.conf")).unwrap(),
        RULE
    );
    assert_eq!(fs::read_to_string(proc.join("register")).unwrap(), RULE);
    fs::write(proc.join("WSLInterop"), ENTRY).unwrap();
    assert_eq!(run(true, false, Mode::Check).1[0], "wsl-interop good");
    assert_eq!(run(true, true, Mode::Apply).0, 0);
}

/// Host-sync and oversight share the same one-line instruction.
#[test]
fn wsl_interop_diagnosis_includes_host_and_recovery() {
    let line = Status::Missing.diagnostic("fixture-host").unwrap();
    assert_eq!(
        line,
        format!("fixture-host WSLInterop missing. Run {REPAIR}")
    );
    assert!(Status::Good.diagnostic("fixture-host").is_none());
    assert!(Status::Unreadable.diagnostic("fixture-host").is_some());
}
