#[path = "../../test_support/python.rs"]
mod test_python;

/// Review, implementation, and research fallbacks can use their headless tools.
#[test]
fn standalone_agy_carries_role_specific_permissions() {
    let mut python = test_python::command();
    assert!(test_python::use_cargo_binary(&mut python, "plangraph"));
    let output = python
        .args([
            "-c",
            r#"
import json
from plangraph.routing_support.clients import AGY_REVIEW_SETTINGS, build_standalone_fallback_command, launch_stdin_payload

def command(role, model):
    argv = build_standalone_fallback_command('agy', 'work', model, role=role)
    assert argv[0] == 'agy' and '--dangerously-skip-permissions' not in argv
    assert argv[-6:] == ['-p', '', '--input-format', 'stream-json', '--output-format', 'stream-json']
    return argv

review = command('review', 'claude-opus-5-5-high')
assert review[:3] == ['agy', '--settings', AGY_REVIEW_SETTINGS]
assert '--mode' not in review
plan = command('review', 'agy/gemini-4-neon-high')
assert plan[plan.index('--mode') + 1] == 'plan'

for role in ['implement', 'research']:
    argv = command(role, 'claude-opus-5-5-high')
    allow = json.loads(argv[argv.index('--settings') + 1])['permissions']['allow']
    assert 'read_file(*)' in allow and 'command(*)' in allow
    assert ('write_to_file(*)' in allow) == (role == 'implement')
    assert '--mode' not in argv

writer = command('implement', 'test')
assert writer[3:5] == ['--model', 'test']
before = list(writer)
for windows, prompt in [(True, 'short'), (False, 'x' * 40000)]:
    payload = launch_stdin_payload(writer, prompt, 'agy.exe', is_nt=windows)
    assert json.loads(payload)['message']['content'] == prompt
    assert writer == before
"#,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
