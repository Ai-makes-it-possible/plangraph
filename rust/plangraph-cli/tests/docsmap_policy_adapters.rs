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
fn preflight_policy_target_is_available_without_a_ci_cli() {
    let root = tempfile::tempdir().unwrap();
    python(
        r#"
from pathlib import Path
from unittest.mock import patch
import sys

sys.path.insert(0, str(Path(sys.argv[1]) / "tools"))
import preflight

root = Path(sys.argv[2])
source = root / "rust/pg-policy/src/main.rs"
source.parent.mkdir(parents=True)
source.write_text("first")
with patch.object(preflight, "ci_data", side_effect=ValueError("stub cargo issued no JSON")) as cli:
    first = preflight.policy_target(root, root / "cache")
    source.write_text("second")
    second = preflight.policy_target(root, root / "cache")
    assert first != second and first.parent == second.parent == root / "cache/policy-bin"
    cli.assert_not_called()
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

with patch.object(preflight, "ci_command", return_value=[sys.argv[2], "ci"]):
    assert merge_gate_core.required_policy(["src/example.rs"]) is not None
    assert merge_gate_core.required_policy(["./DOCS-MAP.D\\policy"]) is None
"#,
        &[Path::new(env!("CARGO_BIN_EXE_plangraph"))],
    );
}
