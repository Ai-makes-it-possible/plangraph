#[path = "../../test_support/python.rs"]
mod test_python;

/// The installed CLI projects an isolated review target through the shared host command.
#[test]
fn review_cargo_environment_cli_projects_scratch_target() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let scratch = tempfile::tempdir().unwrap();
    let target = scratch.path().join("cargo-target");
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["host", "review-cargo-env"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let request = serde_json::json!({
        "env": {"CARGO_TARGET_DIR": "/fixture/ambient", "PLANGRAPH_ADMITTED_CARGO_TARGET": "old"},
        "scratch": scratch.path(),
    });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let env: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(env["CARGO_TARGET_DIR"], serde_json::json!(target));
    assert_eq!(env["CARGO_BUILD_BUILD_DIR"], env["CARGO_TARGET_DIR"]);
    assert_eq!(env["PLANGRAPH_CARGO_TARGET_DIR"], env["CARGO_TARGET_DIR"]);
    assert!(env.get("PLANGRAPH_ADMITTED_CARGO_TARGET").is_none());
}

/// The runner receives a real isolated path for reviews and null for shared leases.
#[test]
fn review_cargo_launch_cli_routes_shared_leases() {
    use serde_json::{json, Value};
    use std::io::Write;
    use std::process::{Command, Stdio};

    let temp = tempfile::tempdir().unwrap();
    let work = temp.path().join("review-workspace");
    let isolated = temp.path().join("isolated");
    let scratch = temp.path().join("scratch");
    let shared = temp.path().join("shared");
    let project = |role, probe_owned, target, scratch| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["host", "review-cargo-env", "--launch"])
            .env("HOME", temp.path())
            .env("XDG_CONFIG_HOME", temp.path())
            .env("PLANGRAPH_CARGO_TARGET_DIR", &shared)
            .env_remove("PLANGRAPH_BUILD_MOUNTS")
            .env_remove("PLANGRAPH_ADMITTED_CARGO_TARGET")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let request = json!({
            "env": {"CARGO_TARGET_DIR": "/fixture/ambient", "FIXTURE_OTHER": "kept"},
            "role": role, "probe_owned": probe_owned, "harness": "claude",
            "work_dir": work, "target": target, "scratch": scratch,
        });
        child
            .stdin
            .take()
            .unwrap()
            .write_all(request.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<(Value, Value)>(&output.stdout).unwrap()
    };

    let (env, path) = project("review", false, None, None);
    assert_eq!(path, json!(work.join("target")));
    assert!(env.get("CARGO_TARGET_DIR").is_none());
    let (env, path) = project("review", false, Some(&isolated), None);
    assert_eq!(path, json!(isolated));
    assert_eq!(env["CARGO_TARGET_DIR"], path);
    let (env, path) = project("review", false, None, Some(&scratch));
    assert_eq!(path, json!(scratch.join("cargo-target")));
    assert_eq!(env["PLANGRAPH_CARGO_TARGET_DIR"], path);
    for (role, owned, target, expected) in [
        ("review", true, None, &shared),
        ("review", true, Some(&isolated), &isolated),
        ("implement", false, Some(&isolated), &shared),
    ] {
        let (env, path) = project(role, owned, target, None);
        assert!(path.is_null());
        assert_eq!(env["CARGO_TARGET_DIR"], json!(expected));
        assert_eq!(env["CARGO_BUILD_BUILD_DIR"], env["CARGO_TARGET_DIR"]);
        assert_eq!(env["FIXTURE_OTHER"], "kept");
        assert!(env.get("CARGO_BUILD_JOBS").is_none());
    }
}

/// Failure to invoke the helper leaves the runner's prepared review environment intact.
#[test]
fn review_launch_keeps_its_prepared_environment_on_helper_failure() {
    let temp = tempfile::tempdir().unwrap();
    let output = test_python::command()
        .current_dir(temp.path())
        .env("HOME", temp.path())
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .args([
            "-c",
            r#"
import asyncio, os, subprocess
from unittest.mock import patch
from plangraph.spawner.launch_spec import _LaunchOwned
from plangraph.spawner.runner import SpawnerRunner

async def launch_without_projection():
    runner = SpawnerRunner(default_cwd=os.getcwd())
    runner._child_envs = _LaunchOwned()
    job = await runner.spawn('Review the fixture', 'claude-haiku-5-5', client='claude',
                             role='review', prepare_launch=True, dry_run=True, gateway_online=False,
                             extra_env={'CARGO_TARGET_DIR': '/fixture/isolated'})
    assert job.status == 'dry_run', job.status
    assert runner._child_envs[job.job_id].get('CARGO_TARGET_DIR') == '/fixture/isolated'

with patch('plangraph.fleet_snapshot._projection_binary', side_effect=RuntimeError('missing')):
    asyncio.run(launch_without_projection())
for error in (FileNotFoundError(), subprocess.CalledProcessError(2, 'pg-spawnd'),
              subprocess.TimeoutExpired('pg-spawnd', 15)):
    with patch('plangraph.fleet_snapshot._projection_binary', return_value='pg-spawnd'), \
         patch('subprocess.check_output', side_effect=error) as call:
        asyncio.run(launch_without_projection())
        assert any(args[0][1:4] == ['host', 'review-cargo-env', '--launch']
                   for args, _ in call.call_args_list)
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
    assert argv[argv.index('--mode') + 1] == 'accept-edits' and '--sandbox' in argv

writer = command('implement', 'test')
assert writer[writer.index('--model') + 1] == 'test'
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
        write_remote_prompt_helpers(scratch.path(), &root.join("src"), python.get_program());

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

/// Keep both remote shell fixtures owner-executable inside the disposable checkout.
#[cfg(unix)]
fn write_remote_prompt_helpers(
    scratch: &std::path::Path,
    source: &std::path::Path,
    python: &std::ffi::OsStr,
) {
    use pg_worker_core::executable_test_support::write_private_executable;

    let bin = scratch.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let python = python.to_str().unwrap();
    let target = serde_json::json!(scratch.join("cargo-target"));
    let source_dir = serde_json::json!(source);
    let module = serde_json::json!(source.join("plangraph/spawner/overflow.py"));
    let python_path = serde_json::json!(python);
    let cli = serde_json::json!(env!("CARGO_BIN_EXE_plangraph"));
    write_private_executable(
        bin.join("pg-spawnd"),
        format!(
            r#"#!{python} -S
import json, os, sys
if sys.argv[1:3] == ['host', 'build-target']:
    print(json.dumps(dict(schema=1, primary={target}, skipped=[], mount=None,
        device=1, inode=1, samples=[], free_bytes=1 << 40, total_bytes=1 << 40)))
elif sys.argv[1:4] == ['host', 'review-cargo-env', '--launch']:
    os.execv({cli}, [{cli}, *sys.argv[1:]])
else:
    sys.exit(2)
"#
        ),
    );
    write_private_executable(
        bin.join("python3"),
        format!(
            r#"#!{python} -S
import os, runpy, sys
assert sys.executable == {python_path}
assert os.environ["PYTHONPATH"] == {source_dir}
import plangraph.spawner.overflow as module
assert module.__file__ == {module}
assert sys.argv[1:3] == ["-m", "plangraph.spawner.cli"]
sys.argv = sys.argv[2:]
runpy.run_module("plangraph.spawner.cli", run_name="__main__")
"#
        ),
    );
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
(binary_dir / 'git').symlink_to(shutil.which('git'))
(binary_dir / 'plangraph').symlink_to(helper)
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
