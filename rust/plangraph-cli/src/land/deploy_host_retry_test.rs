use super::RealSys;
use pg_worker_core::executable_test_support::write_ready_script;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

/// Hold the deploy executable open until the real spawn reports ETXTBSY and retries.
#[test]
fn real_sys_retries_a_busy_deploy_command() {
    let dir = tempfile::tempdir().unwrap();
    let host_sync = write_ready_script(
        dir.path(),
        "host-sync",
        "#!/bin/sh\nprintf 'installed\\n'\n",
    );
    let mut writer = Command::new("sh")
        .args([
            "-c",
            "exec 3>>\"$1\"\nprintf 'ready\\n'\nread -r release",
            "writer",
        ])
        .arg(&host_sync)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    BufReader::new(writer.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready, "ready\n");
    let mut release = writer.stdin.take();
    let result =
        RealSys.run_with_retry_pause(&[host_sync.to_str().unwrap(), "--install-release"], |_| {
            let mut signal = release.take().expect("writer released on the first retry");
            writeln!(signal, "release").unwrap();
            assert!(writer.wait().unwrap().success());
        });
    assert_eq!(result.unwrap(), (true, "installed\n".into()));
    assert!(release.is_none(), "the busy command must reach the retry");
}
