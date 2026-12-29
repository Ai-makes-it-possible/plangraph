use super::*;

/// Preserve the old version check's boundaries and first-line limit.
#[test]
fn preflight_version_rejects_embedded_and_suffix_versions() {
    for (reported, accepted) in [
        ("codex-cli 0.169.0", true),
        ("codex-cli 0.169.0-dev", true),
        ("codex-cli 0.168.99", false),
        ("codex-cli 0.169.0dev", false),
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
                Err("read probe timed out".into())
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
                Err("denial unproven".into())
            },
            |delay| delays.push(delay.as_secs())
        ),
        Err("denial unproven".into())
    );
    assert_eq!(attempts, 4);
    assert_eq!(delays, [60, 180, 600]);
}

/// Keep Windows on its installed shell, independent of Unix tools.
#[test]
fn windows_shell_plan_keeps_comspec() {
    assert_eq!(
        shell_probe(true, Some("fixture-cmd.exe".into())),
        ["fixture-cmd.exe", "/d", "/c", "echo plangraph-ready"]
    );
}

/// The probe retains the actual shell wrapper, isolated home and additive lab rules.
#[cfg(target_os = "linux")]
#[test]
fn resolved_lab_preflight_reuses_wrapper_and_rules() {
    use pg_worker_core::{cargo_build_target::Placement, lab_profile::Lab};
    let fixture = tempfile::tempdir().unwrap();
    let (mut host, _, _) = super::super::super::sandbox_tests::fixture_host(&fixture);
    let run = host.record_path.parent().unwrap();
    let target = fixture.path().join("build");
    let auth_home = fixture.path().join("dedicated");
    for dir in [run, &host.reviews, &target, &auth_home] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(
        &host.record_path,
        serde_json::json!({"cargo_build": Placement::legacy(target)}).to_string(),
    )
    .unwrap();
    let executable = std::env::current_exe().unwrap();
    let codex = fixture.path().join("codex");
    let started = fixture.path().join("codex-started");
    let marker = shlex::try_quote(started.to_str().unwrap()).unwrap();
    pg_worker_core::executable_test_support::write_private_executable(
        &codex,
        format!("#!/bin/sh\ntouch {marker}\nexit 1\n"),
    );
    host.lab = Lab {
        enabled: true,
        jail_bin: Some(executable.clone()),
        writer_home: Some(auth_home.clone()),
        ..Default::default()
    };
    let writer = host
        .writer_command(&codex, Some("fixture"), run, None)
        .unwrap();
    let launch = Launch::resolve(&writer, &codex).unwrap();
    assert_eq!(
        launch.setting("CODEX_HOME"),
        Some(auth_home.canonicalize().unwrap().into())
    );
    let original = launch
        .rules
        .iter()
        .find(|flag| flag.starts_with("permissions.writer.filesystem="))
        .unwrap();
    assert!(original.contains(&format!("{:?}=\"none\"", auth_home.join("auth.json"))));
    let probe = ReadBanProbe::new(&run.join("lab-tmp")).unwrap();
    let bans = ReadBans::current(Some(&auth_home)).unwrap();
    let read = probe.args(&bans, &launch.rules, &executable).unwrap();
    let command = launch.command(&read, Some(&executable)).unwrap();
    assert_eq!(command.get_program(), writer.get_program());
    assert_eq!(command.get_current_dir(), writer.get_current_dir());
    let args: Vec<_> = command.get_args().collect();
    assert!(args
        .windows(2)
        .any(|pair| pair == ["--ro".as_ref(), executable.as_os_str()]));
    assert!(args.iter().any(|arg| arg
        .to_string_lossy()
        .starts_with(original.trim_end_matches('}'))));
    assert!(args.contains(&OsStr::new("--child-start")));
    assert!(!args.contains(&OsStr::new("exec")));
    std::fs::write(auth_home.join("config.toml"), "approval_policy = 'never'").unwrap();
    let refusal =
        super::super::super::test_seam::without_deny(&auth_home.join("auth.json"), || {
            super::super::preflight(&host, &codex, &writer).unwrap_err()
        });
    assert!(refusal.contains("required credential denial"), "{refusal}");
    assert!(!started.exists());
}
