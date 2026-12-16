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

/// Exercise the hermetic worker CLI with the new Rust command on its fixture PATH.
#[cfg(unix)]
#[test]
fn remote_review_preserves_prompt_bytes_with_the_rust_helper() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    for case in ["newline", "blank-line", "shell-literal", "large"] {
        let scratch = tempfile::tempdir().unwrap();
        let mut python = test_python::command();
        pg_worker_core::git_test_support::configure(&mut python, scratch.path());
        let output = python
            .args(["-c", REMOTE_PROMPT, case, env!("CARGO_BIN_EXE_plangraph")])
            .arg(root.join("src"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{case}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(unix)]
const REMOTE_PROMPT: &str = r#"
import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
from plangraph.spawner import overflow as o

case, helper, source = sys.argv[1:]
source = Path(source)
tmp_path = Path.cwd()
prompt = {
    'newline': 'trailing\n',
    'blank-line': 'trailing\n\n',
    'shell-literal': 'literal $(false) .\n',
    'large': 'x' * (300 * 1024),
}[case]
stage = tmp_path / 'stage with spaces'
stage.mkdir()
binary_dir = tmp_path / 'bin'
binary_dir.mkdir()
(binary_dir / 'git').symlink_to(shutil.which('git'))
(binary_dir / 'plangraph').symlink_to(helper)
# The dry-run CLI answers its build-target probe from PATH; a stub keeps the
# test off a release build or an installed pg-spawnd on the host.
spawnd = binary_dir / 'pg-spawnd'
spawnd.write_text(
    f'#!{sys.executable} -S\n'
    'import json, sys\n'
    "if sys.argv[1:3] == ['host', 'build-target']:\n"
    '    print(json.dumps(dict(schema=1, '
    f'primary={str(tmp_path / "cargo-target")!r}, skipped=[], mount=None, '
    'device=1, inode=1, samples=[], free_bytes=1 << 40, total_bytes=1 << 40)))\n'
    'else:\n'
    '    sys.exit(2)\n')
spawnd.chmod(0o700)
origin, repo = tmp_path / 'origin', tmp_path / 'repo'
def git(cwd, *args):
    subprocess.run(['git', '-C', str(cwd), '-c', 'user.name=Test', '-c',
                    'user.email=test@example.invalid', '-c', 'commit.gpgsign=false', *args],
                   check=True, capture_output=True)
git(tmp_path, 'init', '-b', 'main', str(origin))
git(origin, 'commit', '--allow-empty', '-m', 'initial')
git(tmp_path, 'clone', str(origin), str(repo))
policy = tmp_path / 'route-policy.json'
policy.write_text('{"banned_families": [], "off_families": [], "paused_harnesses": {}}')
env = dict(PATH=str(binary_dir), HOME=str(tmp_path), AUTOOS_ROOT=str(tmp_path),
           XDG_STATE_HOME=str(tmp_path / 'state'), PLANGRAPH_OMNIROUTE_LEG_STATE='0',
           PLANGRAPH_ROUTE_POLICY=str(policy))
from plangraph.spawner.prompt_input import compose
sent = compose(prompt, 'review', 'agy', str(repo), 'agy-gemini-4-argon')  # before subprocess.run is faked
real_run = subprocess.run
# A source-only interpreter cannot fall back to an ambient site installation.
(binary_dir / 'python3').write_text(
    f'#!{sys.executable} -S\n'
    'import os, runpy, sys\n'
    f'assert sys.executable == {sys.executable!r}\n'
    f'assert os.environ["PYTHONPATH"] == {str(source)!r}\n'
    'import plangraph.spawner.overflow as module\n'
    f'assert module.__file__ == {str(source / "plangraph/spawner/overflow.py")!r}\n'
    'assert sys.argv[1:3] == ["-m", "plangraph.spawner.cli"]\n'
    'sys.argv = sys.argv[2:]\n'
    'runpy.run_module("plangraph.spawner.cli", run_name="__main__")\n')
(binary_dir / 'python3').chmod(0o700)
received = []
def run(argv, **kwargs):
    if argv[0] == 'scp':
        (stage / 'card.json').write_bytes(o.Path(argv[2]).read_bytes())
        (stage / 'prompt.txt').write_bytes(o.Path(argv[3]).read_bytes())
    if argv[0] == 'ssh' and 'plangraph.spawner.cli' in argv[-1]:
        # Only SSH/SCP are faked: the unchanged shell runs the real CLI parser,
        # prompt-file reader, and dry-run launch path in an isolated environment.
        result = real_run(['/bin/sh', '-c', argv[-1]], capture_output=True, text=True,
                          env=env, timeout=30)
        assert result.returncode == 0, result.stderr
        received.append(json.loads('\n'.join(result.stdout.splitlines()[1:-1])))
        return result
    return SimpleNamespace(returncode=0, stdout=str(stage) if argv[-1] == 'mktemp -d' else '{}')
host = dict(ssh='invented-alias', repo=str(repo), spawner_src=str(source))
options = ['--role', 'review', '--leg', 'agy-gemini-4-hydrogen-medium', '--exclude-family', 'gpt',
           '--override-reason', 'hermetic prompt transport regression', '--dry-run', '--json']
with patch.object(subprocess, 'run', run):
    record = o.remote_spawn('invented', host, {'estimate_tokens': 1000}, prompt, options, automatic=True)
assert received == [record]
assert record['status'] == 'dry_run'
assert record['prompt_sha256'] == hashlib.sha256(sent.encode('utf-8')).hexdigest()


"#;
