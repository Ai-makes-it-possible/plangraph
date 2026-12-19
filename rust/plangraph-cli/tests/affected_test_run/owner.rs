use super::*;
use pg_worker_core::run::group_unix::proc_start_time;
use std::io::{BufRead, BufReader};
use std::os::unix::process::ExitStatusExt;

/// Keep the test child alive while checking the reaper's running and terminal record contract.
#[test]
fn affected_owner_records_live_completion_failure_and_kill() {
    for code in [Some(0), Some(1), None] {
        let fixture = Fixture::new();
        let release = fixture.home.path().join("release");
        assert!(Command::new("mkfifo")
            .arg(&release)
            .status()
            .unwrap()
            .success());
        let mut release = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(release)
            .unwrap();
        executable(
            &fixture.driver,
            r#"#!/bin/sh
[ "$1" = "-m" ] || exit 0
printf '%s\n' "$PLANGRAPH_MCP_OWNER_RECORD"
read -r release < "$FIXTURE/release"
if [ -n "${AFFECTED_OUTCOMES:-}" ]; then
    printf '{"workers":false,"outcomes":{"tests/test_fixture.py::test_fixture":"passed"}}\n' > "$AFFECTED_OUTCOMES"
fi
exit "$EXIT_CODE"
"#,
        );
        let mut runner = fixture
            .command()
            .env("EXIT_CODE", code.unwrap_or_default().to_string())
            .env("PG_AFFECTED_TIMEOUT_SECONDS", "10")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        runner
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&fixture.request()).unwrap())
            .unwrap();
        let pid = runner.id();
        let started = proc_start_time(Path::new("/proc"), pid).unwrap();
        let mut stdout = BufReader::new(runner.stdout.take().unwrap());
        let state = fixture.home.path().join("state/runs");
        let path = (&mut stdout)
            .lines()
            .map(Result::unwrap)
            .map(PathBuf::from)
            .find(|path| path.starts_with(&state));
        let snapshot = path.as_ref().map(|path| fs::read(path).unwrap());
        if code.is_none() && path.is_some() {
            runner.kill().unwrap();
        }
        release.write_all(b"go\n").unwrap();
        let status = runner.wait().unwrap();

        let path = path.expect("the test child did not receive an owner record path");
        let running: Value = serde_json::from_slice(&snapshot.unwrap()).unwrap();
        assert_eq!(running["run_kind"], "affected-tests");
        assert_eq!(running["status"], "running");
        assert_eq!(running["pid"], pid);
        assert_eq!(running["pid_start"], started);
        assert!(running.get("ended").is_none());
        assert!(running.get("exit_code").is_none());
        let final_row: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        if let Some(code) = code {
            assert_eq!(status.code(), Some(code));
            assert_eq!(
                final_row["status"],
                if code == 0 { "completed" } else { "failed" }
            );
            assert_eq!(final_row["exit_code"], code);
            assert!(final_row["ended"].as_f64().unwrap() >= running["started"].as_f64().unwrap());
            assert_eq!(final_row["run_id"], running["run_id"]);
        } else {
            assert_eq!(status.signal(), Some(libc::SIGKILL));
            assert_eq!(final_row, running);
        }
    }
}
