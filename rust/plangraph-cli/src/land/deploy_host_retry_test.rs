use super::RealSys;
use pg_worker_core::executable_test_support::{busy::Writer, write_ready_script};

/// Hold the deploy executable open until the real spawn reports ETXTBSY and retries.
#[test]
fn real_sys_retries_a_busy_deploy_command() {
    let dir = tempfile::tempdir().unwrap();
    let host_sync = write_ready_script(
        dir.path(),
        "host-sync",
        "#!/bin/sh\nprintf 'installed\\n'\n",
    );
    let mut writer = Some(Writer::hold(&host_sync));
    let result =
        RealSys.run_with_retry_pause(&[host_sync.to_str().unwrap(), "--install-release"], |_| {
            writer
                .take()
                .expect("writer released on the first retry")
                .release();
        });
    assert_eq!(result.unwrap(), (true, "installed\n".into()));
    assert!(writer.is_none(), "the busy command must reach the retry");
}
