use std::{
    fs,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[path = "../../test_support/python.rs"]
mod test_python;

fn pytest(dir: &Path, destination: &Path) -> Command {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut command = test_python::command();
    command
        .env(
            "PYTHONPATH",
            std::env::join_paths([repo.join("src"), repo.join("tests")]).unwrap(),
        )
        .env(
            "PLANGRAPH_TEST_FLEET_SPAWND",
            env!("CARGO_BIN_EXE_pg-spawnd"),
        )
        .env("PYTEST_SHARD_SLOWEST_OUT", destination)
        .env("PYTEST_SHARD_SLOWEST_INTERVAL", "0.05")
        .env("PYTEST_DISABLE_PLUGIN_AUTOLOAD", "1")
        .env_remove("PYTEST_ADDOPTS")
        .env_remove("PYTEST_PLUGINS")
        .env_remove("PYTEST_SHARD")
        .current_dir(dir)
        .args([
            "-m",
            "pytest",
            "-q",
            "-p",
            "no:cacheprovider",
            "-p",
            "_split_ci_environment",
            "test_snapshot.py",
        ]);
    command
}

#[test]
fn unwritable_slowest_snapshot_does_not_fail_pytest() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("test_snapshot.py"),
        "def test_pass(): pass\n",
    )
    .unwrap();
    let destination = dir.path().join("directory");
    fs::create_dir(&destination).unwrap();
    let output = pytest(dir.path(), &destination).output().unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    assert!(destination.is_dir());
}

struct RunningPytest(Child);

impl Drop for RunningPytest {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn test_pytest_records_slowest_tests_incrementally_for_timed_out_run() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("test_snapshot.py"),
        "import time\ndef test_slow(): time.sleep(0.35)\ndef test_hang(): time.sleep(30)\n",
    )
    .unwrap();
    let destination = dir.path().join("slowest.txt");
    let mut process = RunningPytest(
        pytest(dir.path(), &destination)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let snapshot = fs::read_to_string(&destination).unwrap_or_default();
        if snapshot.contains("test_snapshot.py::test_slow")
            && snapshot.contains("test_snapshot.py::test_hang")
        {
            return;
        }
        assert!(Instant::now() < deadline, "{snapshot}");
        assert!(process.0.try_wait().unwrap().is_none(), "{snapshot}");
        thread::sleep(Duration::from_millis(50));
    }
}
