#[path = "../../test_support/python.rs"]
mod test_python;

use std::path::Path;

#[test]
fn ready_fixture_uses_the_checkout_template_without_a_host_plangraph() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture = tempfile::tempdir().unwrap();
    let output = test_python::command()
        .args([
            "-c",
            r#"
import sys
from pathlib import Path
sys.path[:0] = sys.argv[2:]
from test_context_guard_ready_v2 import make_ready_fixture
handoff, _, _, env, _, run = make_ready_fixture(Path(sys.argv[1]))
env.pop('AUTOOS_HANDOFF_FORM_CHECK')
completed = run('ready', str(handoff))
sys.stdout.buffer.write(handoff.read_bytes())
raise SystemExit(completed.returncode)
"#,
        ])
        .arg(fixture.path())
        .arg(repo.join("tests"))
        .arg(repo.join("tests/hooks"))
        .env("PATH", fixture.path())
        .env("PLANGRAPH_CI_BIN", env!("CARGO_BIN_EXE_plangraph"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let template = String::from_utf8(output.stdout).unwrap();
    assert!(template.contains("\r\n"));
    assert!(plangraph_cli::handoff_form::check_text(&template).is_empty());
}
