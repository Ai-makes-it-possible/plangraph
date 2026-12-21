use super::deploy_output;
use pg_worker_core::{executable_test_support::write_ready_script, stall::release_busy_fixture};
use std::{fs::OpenOptions, process::Command};

/// Hold the deploy executable open until the real spawn reports ETXTBSY and retries.
#[test]
fn busy_deploy_command_releases_writer_on_first_retry() {
    let dir = tempfile::tempdir().unwrap();
    let host_sync = write_ready_script(
        dir.path(),
        "host-sync",
        "#!/bin/sh\nprintf 'installed\\n'\n",
    );
    let mut writer = Some(OpenOptions::new().append(true).open(&host_sync).unwrap());
    let output = deploy_output(Command::new(host_sync).arg("--install-release"), |pause| {
        release_busy_fixture(&mut writer, pause);
    })
    .unwrap();
    assert!(writer.is_none(), "the writer must be released by a retry");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"installed\n");
}
