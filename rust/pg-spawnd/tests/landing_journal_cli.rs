use std::process::Command;

#[test]
fn fixround_absent_landing_cli_uses_the_unsupported_journal_status() {
    let state = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .arg("launch-landing-journal")
        .arg(state.path().join("missing-plangraph"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}

#[cfg(unix)]
#[test]
fn fixround_landing_journal_preserves_the_helpers_result_and_streams() {
    use std::{io::Write, process::Stdio};

    let state = tempfile::tempdir().unwrap();
    let helper = state.path().join("plangraph");
    pg_worker_core::executable_test_support::write_private_executable(
        &helper,
        "#!/bin/sh\n[ \"$1 $2\" = 'landing journal' ] || exit 9\nIFS= read -r payload\n[ \"$payload\" = '{\"action\":\"preflight\"}' ] || exit 8\nprintf '{\"problems\":[]}\\n'\n",
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .arg("launch-landing-journal")
        .arg(helper)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"{\"action\":\"preflight\"}\n")
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"{\"problems\":[]}\n");
}
