use std::{fs, process::Command};

#[cfg(unix)]
#[path = "../../test_support/cargo_manifest.rs"]
mod cargo_manifest;

#[test]
fn dry_run_plans_the_copy_without_reading_a_checkout_or_writing_units() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().join("home");
    let cwd = fixture.path().join("cwd");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&cwd).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args([
            "bootstrap-memory-copy",
            "missing-checkout",
            "--dry-run",
            "1",
        ])
        .current_dir(&cwd)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .output()
        .unwrap();
    assert!(result.status.success());
    let output = String::from_utf8(result.stdout).unwrap();
    let status = if cfg!(target_os = "linux") {
        "would install"
    } else {
        "unsupported platform for"
    };
    assert!(
        output.contains(&format!("{status} og-memory-copy.timer")),
        "{output}"
    );
    assert_eq!(home.read_dir().unwrap().count(), 0);
    assert_eq!(cwd.read_dir().unwrap().count(), 0);
}

/// The launchers seed the catalog, install the watchdog, and run Omnigraph fail-soft.
#[test]
fn bootstrap_launchers_keep_the_omnigraph_step_after_installation() {
    for text in [
        include_str!("../../../deploy/bootstrap.sh"),
        include_str!("../../../deploy/bootstrap.ps1"),
    ] {
        let seed = text.find("init-and-seed").unwrap();
        let install = text.find("\"install\"").unwrap();
        let omnigraph = text.find("omnigraph_step.py").unwrap();
        assert!(seed < install && install < omnigraph);
        assert!(omnigraph < text.find("bootstrap completed successfully").unwrap());
        assert!(text.contains("Omnigraph skipped: helper unavailable"));
    }
}

/// The Unix dry run prints the Omnigraph plan without invoking either installer.
#[cfg(unix)]
#[test]
fn bootstrap_dry_run_only_executes_read_only_probes() {
    use pg_worker_core::executable_test_support::write_private_executable;
    use std::env;

    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().join("home");
    let bin = fixture.path().join("bin");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&bin).unwrap();
    let log = fixture.path().join("commands");
    let trace = "#!/bin/sh\n[ \"$1\" != -c ] || set -- -c\nprintf '%s\\n' \"$*\" >> \"$PG_BOOTSTRAP_COMMANDS\"\n";
    for program in ["python3", "plangraph"] {
        write_private_executable(bin.join(program), trace);
    }
    let path = env::join_paths(
        [bin]
            .into_iter()
            .chain(env::split_paths(&env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let checkout = cargo_manifest::manifest_dir().join("../..");
    let result = Command::new("bash")
        .arg(checkout.join("deploy/bootstrap.sh"))
        .args(["--dry-run", "--skip-ctx-watchdog"])
        .env("PATH", path)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("PG_BOOTSTRAP_COMMANDS", &log)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let commands = fs::read_to_string(log).unwrap();
    assert_eq!(
        commands.lines().collect::<Vec<_>>(),
        ["-c", "-m plangraph.spawner.stall_watchdog tick --dry-run"]
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("Omnigraph dry-run:"));
    assert_eq!(home.read_dir().unwrap().count(), 0);
}
