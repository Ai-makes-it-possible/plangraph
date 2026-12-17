#[cfg(any(target_os = "linux", windows))]
use super::test_python;
use super::{git, write};
use serde_json::json;
#[cfg(any(target_os = "linux", windows))]
use serde_json::Value;
#[cfg(target_os = "linux")]
use std::collections::BTreeMap;
#[cfg(any(target_os = "linux", windows))]
use std::path::Path;
#[cfg(any(target_os = "linux", windows))]
use std::process::{Command, Output};

/// Run the pinned replay CLI with evidence confined to the fixture.
#[cfg(any(target_os = "linux", windows))]
fn replay(root: &Path, telemetry: &Path, environment: &str, variant: &str) -> Output {
    let windows = (environment == "windows").then(super::inventory::windows_helper);
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    if let Some((_, helper)) = &windows {
        command.env("PLANGRAPH_TEST_FLEET_SPAWND", helper);
    }
    command
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .env("PLANGRAPH_TELEMETRY_DIR", telemetry)
        .env("REPLAY_VARIANT", variant)
        .args([
            "ci",
            "entry-set",
            "--base",
            "HEAD^",
            "--head",
            "HEAD",
            "--root",
        ])
        .arg(root)
        .arg("--python")
        .arg(test_python::command().get_program())
        .args(["--replay", "--environment", environment])
        .output()
        .unwrap()
}

/// Get a replay receipt and its evidence root for the single changed head.
#[cfg(any(target_os = "linux", windows))]
fn receipt(telemetry: &Path, environment: &str) -> (std::path::PathBuf, Value) {
    let directory = std::fs::read_dir(telemetry.join("entry-replay"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let record = serde_json::from_slice(
        &std::fs::read(directory.join(format!("{environment}.json"))).unwrap(),
    )
    .unwrap();
    (directory, record)
}

/// Keep real skips distinct from missing, XPASS and teardown failures in the receipt.
#[test]
#[cfg(target_os = "linux")]
fn ci_select_entry_replay_distinguishes_unsuccessful_python_outcomes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let telemetry = root.join("evidence");
    git(root, &["init", "-q"]);
    git(root, &["commit", "--allow-empty", "-qm", "base"]);
    write(
        root,
        "tests/test_outcomes.py",
        r#"import os
import pytest

variant = os.environ['REPLAY_VARIANT']

@pytest.fixture
def cleanup():
    yield
    if variant == 'teardown':
        pytest.fail('fixture teardown failed')

def test_skip(cleanup):
    pytest.skip('fixture skip')

@pytest.mark.xfail(variant == 'xpass', reason='unexpected success', strict=False)
def test_result():
    pass
"#,
    );
    write(
        root,
        "tests/conftest.py",
        r#"import os

def pytest_collection_modifyitems(config, items):
    if os.environ['REPLAY_VARIANT'] == 'missing' and not config.option.collectonly:
        items[:] = [item for item in items if item.name != 'test_result']
"#,
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "part"]);
    for (variant, skip, result, rc) in [
        ("stable", "skip", "pass", 0),
        ("missing", "skip", "missing", 0),
        ("xpass", "skip", "fail", 0),
        ("teardown", "fail", "pass", 1),
    ] {
        let output = replay(root, &telemetry, "default", variant);
        assert_eq!(output.status.success(), variant == "stable", "{output:?}");
        let (_, record) = receipt(&telemetry, "default");
        assert_eq!(
            record["observations"]["tests/test_outcomes.py::test_skip"],
            json!(vec![skip; 5])
        );
        assert_eq!(
            record["observations"]["tests/test_outcomes.py::test_result"],
            json!(vec![result; 5])
        );
        let attempts = record["attempts"].as_array().unwrap();
        assert_eq!(attempts.len(), 5);
        assert!(attempts.iter().all(|attempt| attempt["returncode"] == rc));
    }
}

/// Keep both streams and the original receipt on a successful retry and on browser replay.
#[test]
#[cfg(target_os = "linux")]
fn ci_select_entry_replay_preserves_attempt_logs_by_environment() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let telemetry = root.join("evidence");
    git(root, &["init", "-q"]);
    git(root, &["commit", "--allow-empty", "-qm", "base"]);
    write(
        root,
        "pytest.ini",
        "[pytest]\nmarkers = browser: browser tests\n",
    );
    write(
        root,
        "tests/test_attempt.py",
        r#"import os
import sys
from pathlib import Path

def test_attempt():
    log_dir = Path(os.environ['AFFECTED_OUTCOMES']).parent
    attempt = int(Path(os.environ['AFFECTED_OUTCOMES']).name.split('-')[1].split('.')[0])
    assert log_dir.is_dir()
    print(f'fixture stdout {attempt}')
    print(f'fixture stderr {attempt}', file=sys.stderr)
    assert os.environ['REPLAY_VARIANT'] != 'flaky' or attempt != 3
"#,
    );
    write(
        root,
        "tests/browser/test_surface.py",
        r#"import pytest

@pytest.mark.browser
def test_surface():
    pass
"#,
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "part"]);

    let red = replay(root, &telemetry, "default", "flaky");
    assert!(!red.status.success());
    assert!(String::from_utf8_lossy(&red.stderr)
        .contains("FLAKY (default): tests/test_attempt.py::test_attempt"));
    let (directory, initial) = receipt(&telemetry, "default");
    assert_eq!(
        initial["observations"]["tests/test_attempt.py::test_attempt"],
        json!(["pass", "pass", "fail", "pass", "pass"])
    );
    let streams = |record: &Value| {
        let mut saved = BTreeMap::new();
        for (index, attempt) in record["attempts"].as_array().unwrap().iter().enumerate() {
            for stream in ["stdout", "stderr"] {
                let path = directory.join(attempt[stream].as_str().unwrap());
                let contents = std::fs::read_to_string(&path).unwrap();
                assert!(contents.contains(&format!("fixture {stream} {}", index + 1)));
                assert!(saved.insert(path, contents).is_none());
            }
        }
        assert_eq!(saved.len(), 10);
        saved
    };
    let mut saved = streams(&initial);
    let record_path = directory.join(initial["record"].as_str().unwrap());
    saved.insert(
        record_path.clone(),
        std::fs::read_to_string(record_path).unwrap(),
    );

    let green = replay(root, &telemetry, "default", "stable");
    assert!(green.status.success(), "{green:?}");
    let (_, stable) = receipt(&telemetry, "default");
    assert_eq!(
        stable["observations"]["tests/test_attempt.py::test_attempt"],
        json!(vec!["pass"; 5])
    );
    assert!(streams(&stable)
        .keys()
        .all(|path| !saved.contains_key(path)));

    let browser = replay(root, &telemetry, "browser", "stable");
    assert!(browser.status.success(), "{browser:?}");
    let (_, browser) = receipt(&telemetry, "browser");
    assert_eq!(
        browser["inventory"]["python"],
        json!(["tests/browser/test_surface.py"])
    );
    assert_eq!(receipt(&telemetry, "default").1, stable);
    for (path, contents) in saved {
        assert_eq!(std::fs::read_to_string(path).unwrap(), contents);
    }
}

/// Inventory the renamed test's changed Windows function without selecting a Unix sibling.
#[test]
fn ci_select_entry_replay_filters_renamed_windows_inventory() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-q"]);
    write(root, "rust/demo/Cargo.toml", "[package]\nname = 'demo'\n");
    write(
        root,
        ".github/workflows/tests.yml",
        "jobs:\n  rust-windows:\n    steps:\n      - run: cargo test -p demo\n",
    );
    let old = "rust/demo/tests/old.rs";
    let new = "rust/demo/tests/renamed.rs";
    let source = "// Unchanged text anchors the renamed file across revisions.\n#[cfg(windows)]\n#[test]\nfn native() { assert_eq!(1, 1); }\n\n#[cfg(unix)]\n#[test]\nfn unix() { assert_eq!(2, 2); }\n";
    write(root, old, source);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    std::fs::remove_file(root.join(old)).unwrap();
    write(root, new, &source.replace("1, 1", "3, 3"));
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "part"]);

    let inventory = super::inventory::read(root);
    assert_eq!(
        inventory,
        json!({"windows": {"python": [], "rust": [["rust/demo/Cargo.toml", new, "native"]]}})
    );
}

/// Exercise the real native Cargo replay and require five successful observations.
#[test]
#[cfg(windows)]
fn ci_select_entry_replay_observes_native_windows_cargo() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let telemetry = root.join("evidence");
    git(root, &["init", "-q"]);
    write(
        root,
        "rust/demo/Cargo.toml",
        "[package]\nname = 'demo'\nversion = '0.0.0'\nedition = '2021'\n",
    );
    write(root, "rust/demo/src/lib.rs", "");
    write(
        root,
        ".github/workflows/tests.yml",
        "jobs:\n  rust-windows:\n    steps:\n      - run: cargo test -p demo\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let path = "rust/demo/tests/native.rs";
    write(
        root,
        path,
        "#![cfg(windows)]\n#[test]\nfn native() { assert!(cfg!(windows)); }\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "part"]);
    let output = replay(root, &telemetry, "windows", "stable");
    assert!(output.status.success(), "{output:?}");
    let (_, record) = receipt(&telemetry, "windows");
    assert_eq!(
        record["observations"][format!("{path}::native")],
        json!(vec!["pass"; 5])
    );
    assert_eq!(record["attempts"].as_array().unwrap().len(), 5);
}
