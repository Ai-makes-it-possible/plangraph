use std::process::Command;

#[test]
fn dry_run_plans_the_copy_without_reading_a_checkout_or_writing_units() {
    let fixture = tempfile::tempdir().unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args([
            "bootstrap-memory-copy",
            "missing-checkout",
            "--dry-run",
            "1",
        ])
        .current_dir(fixture.path())
        .output()
        .unwrap();
    assert!(result.status.success());
    let output = String::from_utf8(result.stdout).unwrap();
    #[cfg(target_os = "linux")]
    assert!(output.contains("would install og-memory-copy.timer"));
    assert_eq!(fixture.path().read_dir().unwrap().count(), 0);
}
