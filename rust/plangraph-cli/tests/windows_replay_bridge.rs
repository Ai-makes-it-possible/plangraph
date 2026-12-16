#[path = "../../test_support/python.rs"]
mod test_python;

/// Landing validates the workflow in Rust without launching a projection helper.
#[test]
fn windows_replay_uses_the_linked_parser_and_reports_landing_errors() {
    let mut python = test_python::command();
    assert!(test_python::use_cargo_binary(&mut python, "plangraph"));
    let fixture = tempfile::tempdir().unwrap();
    let missing = fixture.path().join("missing-helper");
    let result = python
        .env("PLANGRAPH_TEST_FLEET_SPAWND", missing)
        .args([
            "-c",
            r#"
import sys
sys.path.insert(0, '../../tools')
from merge_batch_plan import windows_commands
from merge_batch_util import MergeBatchError

workflow = 'jobs:\n  rust-windows:\n    steps:\n      - run: '
assert windows_commands(workflow + 'cargo test -p demo\n') == [['cargo', 'test', '-p', 'demo']]
for source, expected in [
    ('jobs: [\n', 'cannot parse tests.yml'),
    (workflow + 'echo hi\n', 'zero tests'),
    (workflow + '"cargo test -- bad;arg"\n', 'unsafe Windows Cargo argument'),
]:
    try:
        windows_commands(source)
    except MergeBatchError as exc:
        assert expected in str(exc), str(exc)
    else:
        raise AssertionError(f'accepted {source!r}')
"#,
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
