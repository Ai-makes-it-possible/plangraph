use super::*;

const ENTRY: &str = "enabled\ninterpreter /init\nflags: PF\noffset 0\nmagic 4d5a\n";

/// Installed setup owns the selector without changing the release manifest schema.
#[test]
fn wsl_interop_does_not_require_a_new_release_manifest_kind() {
    use crate::deploy_manifest::Manifest;
    let manifest = Manifest::parse(include_str!("../../../../deploy/manifest.toml")).unwrap();
    assert!(manifest.setup_component(COMPONENT).is_none());
    let home = tempfile::tempdir().unwrap();
    let (_, rows) = crate::setup::run_selected(home.path(), "", Mode::Check, Some(COMPONENT));
    assert_eq!(rows.len(), 1);
    assert!(rows[0].starts_with("wsl-interop "), "{rows:?}");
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
    assert_eq!(
        check(),
        (1, vec!["wsl-interop persistent rule missing".into()])
    );
    let rule = dir.path().join("WSLInterop.conf");
    fs::write(&rule, "different rule").unwrap();
    assert_eq!(
        check(),
        (1, vec!["wsl-interop persistent rule wrong".into()])
    );
    fs::write(&rule, RULE).unwrap();
    assert_eq!(check(), (0, vec!["wsl-interop good".into()]));
    fs::remove_file(&rule).unwrap();
    fs::create_dir(&rule).unwrap();
    assert_eq!(
        check(),
        (2, vec!["wsl-interop persistent rule unreadable".into()])
    );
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
    assert_eq!(code, 1);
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

/// Root apply saves the old rule and writes the kernel's deregistration command.
#[test]
fn wsl_interop_apply_backs_up_a_rule_and_replaces_a_wrong_handler() {
    let dir = tempfile::tempdir().unwrap();
    let proc = dir.path().join("proc");
    let config = dir.path().join("config");
    fs::create_dir(&proc).unwrap();
    fs::create_dir(&config).unwrap();
    let rule = config.join("WSLInterop.conf");
    let entry = proc.join("WSLInterop");
    let register = proc.join("register");
    let previous = ":WSLInterop:M::MZ::/other:PF\n";
    fs::write(&rule, previous).unwrap();
    fs::write(&entry, "disabled\n").unwrap();
    fs::write(&register, "").unwrap();

    let full = report(true, true, &proc, &config, Mode::Apply, false);
    assert_eq!(full.0, 1);
    assert!(full.1[0].contains(REPAIR));
    let explicit = report(true, true, &proc, &config, Mode::Apply, true);
    // Ordinary files record the writes but cannot emulate kernel readback.
    assert_eq!(explicit.0, 2);
    assert!(explicit.1[0].contains("WSLInterop readback wrong"));
    assert!(fs::read(&entry).unwrap().starts_with(b"-1"));
    assert_eq!(fs::read_to_string(register).unwrap(), RULE);
    assert_eq!(fs::read_to_string(rule).unwrap(), RULE);
    let backups: Vec<_> = fs::read_dir(config)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("WSLInterop.conf.plangraph-backup-")
        })
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read_to_string(backups[0].path()).unwrap(), previous);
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
