use super::*;

/// A supervisor that stops after publishing bytes can bind the same verified bytes on retry.
#[cfg(unix)]
#[test]
fn interrupted_policy_publication_recovers_only_matching_inventory() {
    let dir = tempfile::tempdir().unwrap();
    if std::env::var_os("PG_DENIAL_INTERRUPTION_FIXTURE").is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .env("HOME", dir.path())
            .env("PATH", "/usr/bin:/bin")
            .env("PG_DENIAL_INTERRUPTION_FIXTURE", "1")
            .env("PLANGRAPH_NATIVE_WRITER_READ_DENIAL", "1")
            .args(["--exact", std::thread::current().name().unwrap()])
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{output:?}"
        );
        return;
    }
    let (host, _, _) = super::super::super::sandbox_tests::fixture_host(&dir);
    let mut interrupted = serde_json::json!({});
    bind(&host, &mut interrupted).unwrap();
    let mut recovered = serde_json::json!({});
    bind(&host, &mut recovered).unwrap();
    assert_eq!(interrupted[BINDING], recovered[BINDING]);
    assert!(binding(&host, &recovered).unwrap().is_some());
    std::fs::write(binding_path(&host), "[]").unwrap();
    assert!(bind(&host, &mut serde_json::json!({}))
        .unwrap_err()
        .contains(INCONSISTENT));
}
/// Preserve the old version check's boundaries and first-line limit.
#[test]
fn preflight_version_rejects_embedded_and_suffix_versions() {
    for (reported, accepted) in [
        ("codex-cli 0.169.0", true),
        ("codex-cli 0.169.0-dev", true),
        ("codex-cli 0.168.99", false),
        ("codex-cli 0.169.0dev", false),
        ("codex-cli 0.169.0²", false),
        ("codex-cli v0.169.0", false),
        ("unknown\ncodex-cli 0.169.0", false),
    ] {
        assert_eq!(version_at_least_minimum(reported), accepted, "{reported}");
    }
}

/// An early read-probe timeout gets the same retry budget as the other operations.
#[test]
fn bounded_retry_covers_read_probe_timeouts() {
    let mut delays = Vec::new();
    let mut attempts = 0;
    retry(
        || {
            attempts += 1;
            if attempts < 3 {
                Err(io::Error::other("read probe timed out"))
            } else {
                Ok(())
            }
        },
        |delay| delays.push(delay.as_secs()),
    )
    .unwrap();
    assert_eq!(attempts, 3);
    assert_eq!(delays, [60, 180]);
    let mut attempts = 0;
    let mut delays = Vec::new();
    assert_eq!(
        retry(
            || {
                attempts += 1;
                Err(io::Error::other("denial unproven"))
            },
            |delay| delays.push(delay.as_secs())
        )
        .unwrap_err()
        .to_string(),
        "denial unproven"
    );
    assert_eq!(attempts, 4);
    assert_eq!(delays, [60, 180, 600]);
    assert_eq!(
        retry(
            || Err(io::Error::new(io::ErrorKind::InvalidData, "marker changed")),
            |_| panic!("an invalid marker cannot be retried"),
        )
        .unwrap_err()
        .kind(),
        io::ErrorKind::InvalidData
    );
}

/// Keep Windows on its installed shell, independent of Unix tools.
#[test]
fn windows_shell_plan_keeps_comspec() {
    assert_eq!(
        shell_probe(true, Some("fixture-cmd.exe".into())),
        [
            "fixture-cmd.exe",
            "/d",
            "/c",
            "echo plangraph-ready && git cat-file -t HEAD"
        ]
    );
}

/// Reject missing required rules on both fresh and resume argv before invoking Codex.
#[cfg(unix)]
#[test]
fn missing_rule_refuses_before_model_start() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path();
    let codex = home.join("codex");
    pg_worker_core::executable_test_support::write_private_executable(
        &codex,
        "#!/bin/sh\ntouch codex-started\nexit 1\n",
    );
    let bans = ReadBans::fixture([home.join("reader.json"), home.join(".codex/auth.json")]);
    let missing = ReadBans::fixture([]).args(&[]).unwrap();
    for turn in [vec!["exec"], vec!["exec", "resume", "fixture-session"]] {
        let mut writer = Command::new(&codex);
        writer
            .env_clear()
            .env("HOME", home)
            .current_dir(home)
            .args(turn)
            .args(&missing);
        let error = run(home, &codex, &writer, &bans).unwrap_err();
        assert!(error.contains("required credential denial"), "{error}");
        assert!(!home.join("codex-started").exists());
    }
}

/// The lab probe preserves the resolved wrapper and grants only its child executable.
#[cfg(target_os = "linux")]
#[test]
fn resolved_lab_read_probe_keeps_wrapper_and_codex_home() {
    use pg_worker_core::{cargo_build_target::Placement, lab_profile::Lab};
    let fixture = tempfile::tempdir().unwrap();
    let (mut host, _, _) = super::super::super::sandbox_tests::fixture_host(&fixture);
    let run = host.record_path.parent().unwrap();
    let target = fixture.path().join("build");
    let home = fixture.path().join("dedicated");
    let alias = fixture.path().join("linked-codex-home");
    for dir in [run, &host.reviews, &target, &home] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::os::unix::fs::symlink(&home, &alias).unwrap();
    std::fs::write(
        &host.record_path,
        serde_json::json!({"cargo_build": Placement::legacy(target)}).to_string(),
    )
    .unwrap();
    let executable = std::env::current_exe().unwrap();
    host.lab = Lab {
        enabled: true,
        jail_bin: Some(executable.clone()),
        writer_home: Some(alias.clone()),
        ..Default::default()
    };
    let bans = ReadBans::fixture([alias.join("auth.json")]);
    let writer = host
        .writer_command_with_denials(&executable, Some("fixture"), run, Some(&bans))
        .unwrap();
    let launch = Launch::resolve(&writer, &executable).unwrap();
    let effective = PathBuf::from(launch.setting("CODEX_HOME").unwrap());
    assert_eq!(effective, home.canonicalize().unwrap());
    bans.check_codex_home(&effective).unwrap();
    let fixture = ReadDenialProbe::new(&run.join("lab-tmp"), None).unwrap();
    let args = fixture.args(&bans, &launch.rules, &executable).unwrap();
    let command = launch.command(&args, Some(&executable)).unwrap();
    assert_eq!(command.get_program(), writer.get_program());
    assert_eq!(command.get_current_dir(), writer.get_current_dir());
    let args: Vec<_> = command.get_args().collect();
    assert!(args
        .windows(2)
        .any(|pair| pair == ["--ro".as_ref(), executable.as_os_str()]));
    assert!(args.contains(&OsStr::new(pg_worker_core::codex_denial::READ_DENIAL_CHILD)));
    assert!(!args.contains(&OsStr::new("exec")));
}
