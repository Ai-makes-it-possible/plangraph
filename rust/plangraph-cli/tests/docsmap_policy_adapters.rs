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

#[test]
fn shadow_gate_import_stays_offline_and_missing_policy_refuses() {
    python(
        r#"
from pathlib import Path
from unittest.mock import patch
import sys

sys.path.insert(0, str(Path(sys.argv[1]) / "tools"))
import preflight

with patch.object(preflight, "ci_data", side_effect=FileNotFoundError("no CLI")) as cli:
    import merge_gate_core
    cli.assert_not_called()
    assert merge_gate_core.required_policy(["src/example.rs"]) is None
"#,
        &[],
    );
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

#[test]
fn unavailable_policy_key_cannot_reuse_or_build_under_a_fake_key() {
    let root = tempfile::tempdir().unwrap();
    python(
        r#"
from contextlib import nullcontext
from pathlib import Path
from unittest.mock import patch
import json
import os
import sys

sys.path.insert(0, str(Path(sys.argv[1]) / "tools"))
import preflight

root = Path(sys.argv[2])
for error in (FileNotFoundError("no CLI"), ValueError("unknown policy-target"),
              json.JSONDecodeError("no JSON from cargo", "", 0)):
    with patch.object(preflight, "ci_data", side_effect=error) as cli, \
         patch.object(preflight, "cargo_lease", return_value=nullcontext()), \
         patch.object(preflight, "running_disk_refusal", return_value=None), \
         patch.object(preflight, "run") as cargo:
        assert preflight.reuse_policy(root, []) is None
        code, output, binary = preflight.build_policy(root, os.environ, [])
        assert code and "pg-policy cache key unavailable" in output and binary is None
        assert cli.call_count == 2
        cargo.assert_not_called()
"#,
        &[root.path()],
    );
}

#[test]
fn shadow_policy_requires_protected_review_for_fragment_paths() {
    python(
        r#"
from pathlib import Path
from unittest.mock import patch
import sys

sys.path.insert(0, str(Path(sys.argv[1]) / "tools"))
import merge_gate_core
import preflight

def facts(path, required):
    sha = "a" * 40
    return dict(head_sha_at_check=sha, head_sha_now=sha, required_checks=sorted(required),
                ci_checks=[dict(name=name, head_sha=sha, status="completed", conclusion="success")
                           for name in required],
                seats=[dict(family="xiaomi", verdict="VERDICT: ACCEPT", pinned=False, open_findings=[])],
                writer_families=["openai"], changed_paths=[path], tier="standard",
                plan_key="demo:ITEM", item_key="demo:ITEM", preflight_present=True,
                main_changed_production_paths=[])

with patch.object(preflight, "ci_command", return_value=[sys.argv[2], "ci"]):
    for path in (".docs-map", "docs-map.d", "./DOCS-MAP.D\\policy", "docs-map.d/rule.map",
                 "docs-map.d-other/policy", "src/example.rs"):
        policy = merge_gate_core.required_policy([path])
        assert policy is not None, path
        required, _ = policy
        evidence = facts(path, required)
        with patch.object(merge_gate_core, "ci_data", side_effect=AssertionError("impure decision")) as cli:
            result = merge_gate_core.decide(evidence, policy)
            if path in ("docs-map.d-other/policy", "src/example.rs"):
                assert result.outcome == "GO", (path, result)
            else:
                assert (result.outcome, result.code) == ("REFUSE", "gate_path"), (path, result)
                assert merge_gate_core.decide(evidence, required).code == "gate_path"
            cli.assert_not_called()
"#,
        &[Path::new(env!("CARGO_BIN_EXE_plangraph"))],
    );
}
