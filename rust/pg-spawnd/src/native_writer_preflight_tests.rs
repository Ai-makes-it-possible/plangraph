use super::*;
use crate::native_writer_host::sandbox_tests::fixture_host;
use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::process::{ExitStatus, Output};

/// A denied Git or Cargo path stops the turn before launching the model.
#[test]
fn native_preflight_refuses_unwritable_git_or_cargo_before_the_model() {
    let tmp = tempfile::tempdir().unwrap();
    let (host, _, _) = fixture_host(&tmp);
    let run = host.record_path.parent().unwrap();
    fs::create_dir_all(run).unwrap();
    let fake = tmp.path().join("codex");
    fs::write(
        tmp.path().join("config.toml"),
        "approval_policy = \"never\"\n",
    )
    .unwrap();
    let mut writer = host.writer_command(&fake, None, run).unwrap();
    writer.env("CODEX_HOME", tmp.path());
    for denied in ["git", "cargo"] {
        let mut inspected = false;
        let result = preflight_with(&host, &fake, &writer, |cmd, _| {
            let args: Vec<_> = cmd.get_args().collect();
            let denied_write = cmd.get_program() == fake.as_os_str()
                && args.iter().any(|arg| *arg == "--child-check-writes");
            if denied_write {
                inspected = true;
                assert!(args.iter().any(|arg| *arg == "git"));
                assert!(args.iter().any(|arg| *arg == "cargo"));
            }
            Ok(Output {
                status: ExitStatus::from_raw(if denied_write { 256 } else { 0 }),
                stdout: Vec::new(),
                stderr: if denied_write {
                    format!("preflight_write: {denied}\n").into_bytes()
                } else {
                    Vec::new()
                },
            })
        });
        assert_eq!(result.unwrap_err(), format!("preflight_write: {denied}"));
        assert!(inspected);
    }
}
