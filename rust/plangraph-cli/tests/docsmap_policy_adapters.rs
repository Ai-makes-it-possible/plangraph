//! Verify the compatibility callers without compiling a policy binary from Python.
#[path = "../../test_support/python.rs"]
mod test_python;

use std::path::Path;

fn python(script: &str, args: &[&Path]) {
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

#[test]
fn preflight_policy_target_uses_staged_cli_and_keys_all_build_inputs() {
    let root = tempfile::tempdir().unwrap();
    python(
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
    for name in ("rust/pg-policy/src/main.rs", "rust/worker-core/src/writer_docs_map.rs",
                 "rust/pg-reap/src/lib.rs", "rust/test_support/python.rs",
                 ".cargo/config.toml", "rust/.cargo/config.toml"):
        source = root / name
        source.parent.mkdir(parents=True, exist_ok=True)
        source.write_text("first")
        first = preflight.policy_target(root, cache)
        stale = first / "debug" / ("pg-policy.exe" if os.name == "nt" else "pg-policy")
        stale.parent.mkdir(parents=True)
        stale.write_text("old executable")
        stale.chmod(0o755)
        source.write_text("second")
        second = preflight.policy_target(root, cache)
        assert first != second, name
        assert first.parent == second.parent == cache / "policy-bin", name
        assert preflight.policy_cached_executable(first) == stale
        assert preflight.policy_cached_executable(second) is None, name
    assert run.call_count == 12
    assert all(call.args[0] == [native, "ci", "data", "policy-target"] for call in run.call_args_list)
"#,
        &[root.path(), Path::new(env!("CARGO_BIN_EXE_plangraph"))],
    );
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
