use std::{fs, process::Command};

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
