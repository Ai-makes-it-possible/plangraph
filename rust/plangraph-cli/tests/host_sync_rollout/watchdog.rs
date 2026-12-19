use super::*;

/// The native installer preserves Linux watchdog template paths and file-only probe admission.
#[test]
fn linux_watchdog_uses_manifest_templates_and_requires_file_config_for_the_probe() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    for (env, configured) in [
        (None, false),
        (Some(""), false),
        (Some("PLANGRAPH_PROBE_HOSTS=fixture"), false),
        (Some("PLANGRAPH_PROBE_NOTIFY_CMD=\"\""), false),
        (Some("PLANGRAPH_PROBE_HOSTS=fixture\nPLANGRAPH_PROBE_NOTIFY_CMD=notify --json"), true),
        (Some("# comment\nbare-token\nPLANGRAPH_PROBE_HOSTS=fixture\nPLANGRAPH_PROBE_NOTIFY_CMD=notify --json=a"), true),
        (Some("PLANGRAPH_PROBE_HOSTS=fixture\nPLANGRAPH_PROBE_NOTIFY_CMD=\"notify --json\""), true),
    ] {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config/plangraph");
        fs::create_dir_all(&config).unwrap();
        if let Some(env) = env { fs::write(config.join("watchdog.env"), env).unwrap(); }
        let destination = home.path().join("units");
        write_executable(home.path().join("systemctl"), "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/systemctl.log\"\n");
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env_clear().env("HOME", home.path()).env("PATH", home.path())
            .env("PLANGRAPH_PROBE_HOSTS", "ambient-worker").env("PLANGRAPH_PROBE_NOTIFY_CMD", "ambient-notify")
            .arg("linux-watchdog-install").arg(&repo).arg("/fixture/python").arg(&destination).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let calls = fs::read_to_string(home.path().join("systemctl.log")).unwrap();
        assert_eq!(calls.contains("--user disable --now plangraph-remote-probe.timer"), !configured);
        assert!(calls.contains("--user enable --now plangraph-stall-watchdog.timer"));
        for unit in ["plangraph-stall-watchdog.service", "plangraph-remote-probe.service"] {
            let rendered = fs::read_to_string(destination.join(unit)).unwrap();
            assert!(rendered.contains(&format!("WorkingDirectory={}", repo.display())));
            assert!(rendered.contains("ExecStart=\"/fixture/python\""));
        }
    }
}
