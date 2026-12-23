use crate::launch::LaunchAdapter;
use serde_json::json;
use std::time::Duration;

/// Both error paths of the launch adapter redact all of stderr before they cut one line out.
#[test]
fn a_key_on_stderr_leaves_no_line_in_a_launch_error() {
    let dir = tempfile::tempdir().unwrap();
    let mark = |edge: &str| ["-----", edge, " TEST PRIVATE", " KEY-----"].concat();
    let body: String = (0..8)
        .map(|line| format!("invented{line}body\\n"))
        .collect();
    let (begin, end) = (mark("BEGIN"), mark("END"));
    for (stderr, code) in [
        // Exit 2 reports the first line, any other exit the last one.
        (format!("{begin}\\n{body}{end}\\n"), 2),
        (format!("banner\\n{begin}\\n{body}"), 7),
        (format!("{begin}\\n{body}{end}\\nbanner\\n"), 2),
    ] {
        let path = dir.path().join(format!("launch-{code}-{}", stderr.len()));
        pg_worker_core::executable_test_support::write_private_executable(
            &path,
            format!("#!/bin/sh\nprintf -- '{stderr}' >&2\nexit {code}\n"),
        );
        let adapter = LaunchAdapter::from_lookup(&|key| {
            (key == "PG_SPAWND_LAUNCH_CMD").then(|| path.clone().into_os_string())
        });
        let message = adapter
            .request(dir.path(), &json!({}), Duration::from_secs(5))
            .err()
            .unwrap()
            .into_error_data()
            .message;
        assert!(!message.contains("invented"), "{message}");
        assert!(message.contains("[REDACTED]"), "{message}");
    }
}
