//! Verify the compatibility callers without compiling a policy binary from Python.
#[path = "../../test_support/python.rs"]
mod test_python;

use std::{
    fs,
    path::{Path, PathBuf},
};

/// Run a compatibility adapter against the Python sources from this checkout.
fn python(script: &str, args: &[&Path]) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = test_python::command()
        .arg("-c")
        .arg(script)
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

/// Inspect a cache lookup and assert the adapter calls the staged Rust CLI exactly once.
fn preflight_policy_lookup(root: &Path) -> (PathBuf, Option<PathBuf>) {
    let native = Path::new(env!("CARGO_BIN_EXE_plangraph"));
    let output = python(
        r#"
from pathlib import Path
from unittest.mock import patch
import os
import sys

sys.path.insert(0, str(Path(sys.argv[1]) / "tools"))
import preflight

root = Path(sys.argv[2])
native = sys.argv[3]
cache = root / "cache"
with patch.dict(os.environ, {"PLANGRAPH_CI_BIN": native}), \
     patch.object(preflight.subprocess, "run", wraps=preflight.subprocess.run) as run:
    first = preflight.policy_target(root, cache)
    print(__import__("json").dumps([first, preflight.policy_cached_executable(first), [call.args[0] for call in run.call_args_list]], default=str))
"#,
        &[root, native],
    );
    let (key, executable, calls): (PathBuf, Option<PathBuf>, Vec<Vec<PathBuf>>) =
        serde_json::from_slice(&output).unwrap();
    assert_eq!(
        calls,
        [vec![
            native.to_path_buf(),
            "ci".into(),
            "data".into(),
            "policy-target".into(),
        ]]
    );
    (key, executable)
}

/// Each build input must invalidate the cache key and keep the old executable out of the lookup.
#[test]
fn preflight_policy_target_uses_staged_cli_and_keys_all_build_inputs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cache = root.join("cache");
    let policy_bin = cache.join("policy-bin");
    for name in [
        "rust/pg-policy/src/main.rs",
        "rust/worker-core/src/writer_docs_map.rs",
        "rust/pg-reap/src/lib.rs",
        "rust/test_support/python.rs",
        ".cargo/config.toml",
        "rust/.cargo/config.toml",
    ] {
        let source = root.join(name);
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, "first").unwrap();
        let (first, _) = preflight_policy_lookup(root);
        assert_eq!(first.parent(), Some(policy_bin.as_path()), "{name}");
        let debug = first.join("debug");
        fs::create_dir_all(&debug).unwrap();
        let stale = debug.join(format!("pg-policy{}", std::env::consts::EXE_SUFFIX));
        #[cfg(unix)]
        pg_worker_core::executable_test_support::write_executable(&stale, "old executable");
        #[cfg(not(unix))]
        fs::write(&stale, "old executable").unwrap();
        assert_eq!(preflight_policy_lookup(root), (first.clone(), Some(stale)));
        fs::write(&source, "second").unwrap();
        let (second, executable) = preflight_policy_lookup(root);
        assert_ne!(first, second, "{name}");
        assert_eq!(second.parent(), Some(policy_bin.as_path()), "{name}");
        assert!(executable.is_none(), "{name}");
    }
}

/// Run the installed command with an empty PATH and a nonrepo cwd.
fn shadow(path: &str, malformed: bool) -> (String, i32) {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/merge-gate-parity.json")).unwrap();
    let mut facts = fixture["cases"][0]["facts"].clone();
    facts["changed_paths"] = serde_json::json!([path]);
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("facts.json");
    let bytes = if malformed {
        b"invalid".to_vec()
    } else {
        serde_json::to_vec(&facts).unwrap()
    };
    fs::write(&file, &bytes).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .env_clear()
        .env("PATH", root.path())
        .current_dir(root.path())
        .args(["ci", "merge-gate", "facts.json"])
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(fs::read(&file).unwrap(), bytes);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    (
        String::from_utf8(output.stdout).unwrap(),
        output.status.code().unwrap(),
    )
}

/// The native entry needs only its release policy and the supplied UTF-8 facts.
#[test]
fn shadow_gate_import_stays_offline_and_missing_policy_refuses() {
    assert_eq!(
        shadow("src/example.rs", false),
        ("GO aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n".into(), 0)
    );
    assert_eq!(
        shadow("src/example.rs", true),
        ("REFUSE ci_pending facts unavailable or invalid\n".into(), 1)
    );
}

/// Both docs-map layouts are protected even with green CI and accepting reviews.
#[test]
fn shadow_policy_requires_protected_review_for_fragment_paths() {
    for path in [
        ".docs-map",
        "docs-map.d",
        "./DOCS-MAP.D\\policy",
        "docs-map.d/rule.map",
    ] {
        assert_eq!(
            shadow(path, false),
            (
                "REFUSE gate_path protected or unverified changed path\n".into(),
                1
            ),
            "{path}"
        );
    }
    for path in ["docs-map.d-other/policy", "src/example.rs"] {
        assert_eq!(
            shadow(path, false),
            ("GO aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n".into(), 0),
            "{path}"
        );
    }
}
