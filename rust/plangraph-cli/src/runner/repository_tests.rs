use super::*;
use pg_worker_core::executable_test_support::{
    write_executable_with_mode, write_private_executable,
};

/// Populate a token fixture without ever placing its bytes on a process command line.
fn token_file(dir: &Path, mode: u32) -> PathBuf {
    let path = dir.join("registration-token");
    write_executable_with_mode(&path, b"fixture-token\n", mode);
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, mode);
    path
}

/// The credential file is consumed before configuration validation and on unsafe mode.
#[test]
fn repository_token_is_consumed_even_when_configuration_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = token_file(dir.path(), 0o600);
    let err = run(
        dir.path(),
        false,
        &[
            "--token-file".into(),
            path.to_string_lossy().into_owned(),
            "--config".into(),
            dir.path()
                .join("missing.toml")
                .to_string_lossy()
                .into_owned(),
        ],
    )
    .unwrap_err();
    assert!(err.contains("missing.toml"));
    assert!(!err.contains("fixture-token"));
    assert!(!path.exists());

    let path = token_file(dir.path(), 0o644);
    assert!(take_token(&path).unwrap_err().contains("0600"));
    assert!(!path.exists());

    let target = token_file(dir.path(), 0o600);
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert!(take_token(&link).is_err());
    assert!(!link.is_symlink());
    assert!(target.exists());
}

/// Extract the same pinned tarball the service consumes, and refuse a wrong pin.
#[test]
fn repository_runner_tarball_supplies_the_unprivileged_service() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("package");
    fs::create_dir_all(package.join("bin")).unwrap();
    for part in ["config.sh", "bin/runsvc.sh"] {
        fs::write(package.join(part), b"fixture package file\n").unwrap();
    }
    let tar = dir.path().join("fake.tar.gz");
    assert!(Command::new("tar")
        .args(["-czf"])
        .arg(&tar)
        .arg("-C")
        .arg(&package)
        .arg(".")
        .status()
        .unwrap()
        .success());
    let pin = super::super::download::sha256_file(&tar).unwrap();
    assert!(verified_archive(&tar, &"0".repeat(64)).is_err());
    let dest = dir.path().join("runner");
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join(".runner"), b"existing registration").unwrap();
    fs::create_dir(dest.join("_work")).unwrap();
    let mut extract = Command::new("tar");
    extract.current_dir(&dest);
    unpack(&mut extract, verified_archive(&tar, &pin).unwrap()).unwrap();
    assert_eq!(
        fs::read(dest.join("bin/runsvc.sh")).unwrap(),
        b"fixture package file\n"
    );
    assert_eq!(
        fs::read(dest.join(".runner")).unwrap(),
        b"existing registration"
    );
    assert!(dest.join("_work").is_dir());

    let unit = unit_contents("runner1", &dest, dir.path()).unwrap();
    assert!(unit.contains("User=runner1\n"));
    assert!(unit.contains(&format!("WorkingDirectory={}\n", dest.display())));
    assert!(unit.contains(&format!("ExecStart={}/runsvc.sh\n", dest.display())));
    assert!(!unit.contains("TOKEN"));
    assert!(unit_contents("runner1", Path::new("/tmp/\nUser=root"), dir.path()).is_err());
}

/// Stop and remove the local service even with a drifted template or unreadable identity.
#[test]
fn repository_unregister_retires_drifted_and_corrupt_services() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = super::super::config::sample();
    let runner = fixture_registration();
    let host = fixture_host(dir.path(), &cfg, &runner);
    for unit in [host.unit_text.as_bytes(), b"old unit template"] {
        fs::write(&host.unit, unit).unwrap();
        fs::write(host.root.join(".runner"), "corrupt registration").unwrap();
        assert!(host
            .apply(false, "fixture-token", |_| panic!(
                "register must refuse drift"
            ))
            .is_err());
        let mut calls = Vec::new();
        let error = host
            .apply(true, "fixture-token", |args| {
                calls.push(args.join(" "));
                Ok(())
            })
            .unwrap_err();
        assert!(error.contains("local service cleanup completed"));
        assert!(!error.contains("fixture-token"));
        assert_eq!(
            calls,
            [
                "disable --now plangraph-runner-fixture.service",
                "daemon-reload"
            ]
        );
        assert!(!host.unit.exists());
    }
}

/// Missing or non-executable launchers require repair even with valid runner state.
#[test]
fn repository_detects_each_missing_launcher() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = super::super::config::sample();
    let registration = fixture_registration();
    let host = fixture_host(dir.path(), &cfg, &registration);
    let launcher = b"fake launcher";
    for name in ["config.sh", "runsvc.sh"] {
        let path = host.root.join(name);
        assert!(host.launcher_needs_repair());
        fs::write(&path, launcher).unwrap();
        assert!(host.launcher_needs_repair());
        write_private_executable(path, launcher);
    }
    assert!(!host.launcher_needs_repair());
    fs::remove_file(host.root.join("config.sh")).unwrap();
    assert!(host.launcher_needs_repair());
}

/// Each approved label enrolls through `[repository_runner]`; any other one is refused.
#[test]
fn repository_runner_accepts_each_approved_label() {
    let example = include_str!("../../../../docs/operations/ci-runners.example.toml");
    for (label, approved) in [
        ("plangraph-linux-dell", true),
        ("plangraph-linux-ws", true),
        ("plangraph-linux-ws-2", true),
        ("plangraph-linux-ws-3", true),
        ("plangraph-linux-ws-4", false),
        ("plangraph-linux-tower", true),
        ("plangraph-linux-unknown", false),
    ] {
        let text = format!(
            "count = 1\n{example}\n[repository_runner]\nrepository = \"fixture/project\"\nuser_index = 1\nlabel = \"{label}\"\n"
        );
        let parsed = super::super::config::Config::parse(&text);
        assert_eq!(parsed.is_ok(), approved, "{label}");
    }
}

/// Supply stable local fixture coordinates for lifecycle and serialization tests.
fn fixture_registration() -> Registration {
    Registration {
        repository: "fixture/project".into(),
        user_index: 1,
        label: "plangraph-linux-dell".into(),
    }
}

/// Build a local host fixture without touching accounts or the system manager.
fn fixture_host<'a>(root: &Path, cfg: &'a Config, runner: &'a Registration) -> Host<'a> {
    Host {
        cfg,
        runner,
        user: "runner1".into(),
        home: root.to_owned(),
        root: root.to_owned(),
        unit: root.join("plangraph-runner-fixture.service"),
        unit_text: unit_contents("runner1", root, root).unwrap(),
        url: format!("https://github.com/{}", runner.repository),
    }
}

/// Read the runner's actual persisted casing and BOM while refusing another enrollment.
#[test]
fn repository_reads_runner_format_with_and_without_a_bom() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = super::super::config::sample();
    let runner = fixture_registration();
    let host = fixture_host(dir.path(), &cfg, &runner);
    let path = host.root.join(".runner");
    let body = serde_json::json!({
        "agentId": 14,
        "agentName": runner.label,
        "gitHubUrl": host.url,
        "workFolder": "_work",
    });
    for prefix in ["", "\u{feff}"] {
        fs::write(&path, format!("{prefix}{body}")).unwrap();
        assert_eq!(host.registered(), Ok(true), "{prefix:?}");
    }
    for (key, value) in [
        ("agentId", serde_json::json!(0)),
        ("agentName", serde_json::json!("another-runner")),
        (
            "gitHubUrl",
            serde_json::json!("https://github.com/fixture/another"),
        ),
        ("workFolder", serde_json::json!("another-work")),
        ("ephemeral", serde_json::json!(true)),
    ] {
        let mut attempt = body.clone();
        attempt[key] = value;
        fs::write(&path, attempt.to_string()).unwrap();
        assert!(host.registered().is_err(), "{key}");
    }
}
