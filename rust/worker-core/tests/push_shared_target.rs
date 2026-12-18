#[cfg(test)]
#[path = "../../test_support/python.rs"]
mod test_python;

/// The Python preflight and root pytest boundaries strip Git bindings from child environments.
#[test]
fn python_test_boundaries_use_git_discovery_and_strip_config_prefixes() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = test_python::command()
        .current_dir(repo)
        .args(["-c", PYTHON_TEST_ENVIRONMENT])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

const PYTHON_TEST_ENVIRONMENT: &str = r#"
import importlib.util
import runpy
import subprocess
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

def decorator(func=None, **kwargs):
    return func if func is not None else lambda f: f

# Load the root plugin explicitly even when a nested suite already owns the module name.
root = Path.cwd()
sys.path[:0] = [str(root / 'tools'), str(root / 'tests')]
sys.modules.update(conftest=object(), pytest=SimpleNamespace(
    fixture=decorator, hookimpl=decorator, UsageError=ValueError,
    fail=SimpleNamespace(Exception=RuntimeError)))
spec = importlib.util.spec_from_file_location('root_conftest', root / 'tests/conftest.py')
root_plugin = importlib.util.module_from_spec(spec)
spec.loader.exec_module(root_plugin)
preflight = runpy.run_path(str(root / 'tools/preflight.py'))['test_environment']

inherited = dict(GIT_DIR='caller', GIT_FUTURE_BINDING='caller', GIT_PREFIX='prefix/',
                 GIT_CONFIG='caller', GIT_CONFIG_GLOBAL='caller', GIT_CONFIG_NOSYSTEM='1',
                 GIT_CONFIG_COUNT='1', GIT_CONFIG_KEY_7='caller', GIT_CONFIG_VALUE_7='caller',
                 git_config_future='caller', PATH='preserved', GIT_SSH_COMMAND='preserved')
before = dict(inherited)
with tempfile.TemporaryDirectory() as directory:
    path = Path(directory)
    def discover(command, **kwargs):
        assert command == ['git', 'rev-parse', '--local-env-vars']
        assert kwargs['env'] == inherited and kwargs['cwd'] == path
        return 'GIT_DIR\nGIT_FUTURE_BINDING\n'
    with patch.object(subprocess, 'check_output', discover):
        for boundary in (preflight, root_plugin._test_environment):
            assert boundary(path, inherited) == {'PATH': 'preserved', 'GIT_SSH_COMMAND': 'preserved'}
            assert inherited == before
"#;

#[test]
fn python_tool_change_selects_the_rust_integration_test_that_names_it() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = test_python::command()
        .current_dir(repo)
        .args(["-c", PYTHON_TOOL_SELECTION])
        .output()
        .expect("run the Rust preflight selector fixture");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

const PYTHON_TOOL_SELECTION: &str = r#"
import os
import subprocess
import sys
import tempfile
from pathlib import Path
sys.path.insert(0, 'tools')
import preflight

with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    git_env = dict(os.environ, GIT_AUTHOR_NAME='Fixture', GIT_AUTHOR_EMAIL='fixture@example.invalid',
                   GIT_COMMITTER_NAME='Fixture', GIT_COMMITTER_EMAIL='fixture@example.invalid')
    def git(*args):
        subprocess.run(['git', *args], cwd=root, env=git_env, check=True, capture_output=True)
    def put(path, text):
        target = root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding='utf-8')
    git('init', '-q')
    put('tools/preflight.py', '# before')
    put('rust/Cargo.toml', '[workspace]\nmembers = ["worker-core"]\n')
    put('rust/worker-core/Cargo.toml', '[package]\nname = "worker-core"\nversion = "0.1.0"\n')
    put('rust/worker-core/src/lib.rs', '')
    put('rust/worker-core/tests/push_shared_target.rs', 'const TOOL: &str = "tools/preflight.py";')
    put('rust/worker-core/tests/unrelated.rs', 'const TOOL: &str = "tools/other.py";')
    put('tests/test_preflight.py', '# exercises preflight')
    git('add', '.')
    git('commit', '-qm', 'baseline')
    put('tools/preflight.py', '# after')
    git('add', '.')
    git('commit', '-qm', 'change tool')
    commands = preflight.rust_commands(root, 'HEAD^', 'HEAD')
    assert commands == [['cargo', 'test', '-p', 'worker-core', '--test', 'push_shared_target']], commands
    brief_tests = preflight.brief_test_files(root, ['tools/preflight.py'])
    assert brief_tests == ['rust/worker-core/tests/push_shared_target.rs', 'tests/test_preflight.py']
    try:
        preflight.require_brief_test_files(brief_tests, ['tests/test_preflight.py'])
    except preflight.FailFamily as exc:
        assert 'rust/worker-core/tests/push_shared_target.rs' in str(exc), exc
    else:
        raise AssertionError('brief missing the Rust test passed')
    preflight.require_brief_test_files(brief_tests, brief_tests)
"#;

#[cfg(unix)]
/// Both the policy build and the selected tests must hold the shared target lease.
#[test]
fn preflight_overrides_private_target_and_holds_shared_lease() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let tmp = tempfile::tempdir().unwrap();
    let stub = tmp.path().join("stub");
    std::fs::create_dir(&stub).unwrap();
    let shared = tmp.path().join("shared");
    let policy_key = shared.join("policy-bin/fixture-key");
    let cli = pg_worker_core::executable_test_support::write_ready_script(
        &stub,
        "plangraph",
        r#"#!/bin/sh
case "$*" in
    'rust-build env'|'rust-build env '*) printf 'CARGO_INCREMENTAL=1\nCARGO_BUILD_JOBS=7\n' ;;
    'ci data preflight-scrub-base') printf '"HEAD"\n' ;;
    'ci data policy-target') printf '%s\n' "$FIXTURE_POLICY_TARGET_JSON" ;;
    'ci data preflight-failure') printf '"fixture failure"\n' ;;
    *) exit 2 ;;
esac
"#,
    );
    let path = format!(
        "{}:{}",
        stub.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let output = test_python::command()
        .current_dir(&repo)
        .env("PATH", path)
        .env("PLANGRAPH_CI_BIN", cli)
        .env(
            "FIXTURE_POLICY_TARGET_JSON",
            serde_json::to_string(&policy_key).unwrap(),
        )
        .env_remove("CI")
        .env("RUSTC_WRAPPER", "fixture-rustc-wrapper")
        .env_remove("PLANGRAPH_CARGO_TARGET_CAP_GB")
        .env_remove("CARGO_INCREMENTAL")
        .env_remove("CARGO_BUILD_JOBS")
        .env("PYTHONPATH", repo.join("src"))
        .env_remove(pg_worker_core::cargo_build_target::PIN_ENV)
        .env_remove(pg_worker_core::cargo_build_target::BUILD_MOUNTS)
        .env("PLANGRAPH_CARGO_TARGET_DIR", shared)
        .env("CARGO_TARGET_DIR", tmp.path().join("private"))
        .args(["-c", r#"
import importlib.util, json, os, sys, tempfile
from pathlib import Path
from unittest.mock import patch
import plangraph.spawner.host_ready as h
from plangraph.spawner.host_ready import cargo_lease, shared_cargo_target
spec = importlib.util.spec_from_file_location('preflight', 'tools/preflight.py')
p = importlib.util.module_from_spec(spec)
spec.loader.exec_module(p)
shared = Path(os.environ['PLANGRAPH_CARGO_TARGET_DIR'])
assert shared_cargo_target() == shared
seen = []
def run(command, cwd, env):
    if command[:2] == ['cargo', 'build']:
        # pg-policy builds in a directory of its own inside the shared target.
        assert Path(env['CARGO_TARGET_DIR']).parent == shared / 'policy-bin'
    else:
        assert env['CARGO_TARGET_DIR'] == str(shared)
    assert env['CARGO_INCREMENTAL'] == '1' and env['CARGO_BUILD_JOBS'] == '7'
    if command[0] == 'cargo':
        try:
            with cargo_lease(exclusive=True):
                raise AssertionError('preflight did not lease shared target')
        except OSError:
            pass
        seen.append(command)
        if command[1] == 'build':
            built = Path(tempfile.mkdtemp()) / 'pg-policy'
            built.write_text('')
            return 0, json.dumps(dict(reason='compiler-artifact', executable=str(built),
                                      target=dict(name='pg-policy', kind=['bin'])))
    return 0, ''
with patch.object(p, 'run', run), patch.object(p, 'rust_commands', return_value=[['cargo', 'test']]):
    assert p.main(['--base', 'HEAD', '--fast']) == 0
# The policy step's one pg-policy build runs first, under the same shared lease.
assert len(seen) == 2 and seen[0][:2] == ['cargo', 'build'], seen
config = Path(p.__file__).resolve().parents[1] / 'rust/.config/nextest.toml'
assert seen[1] == [
    'cargo', 'nextest', 'run', '--config-file', str(config), '--profile', 'default',
    '--no-fail-fast', '--no-tests=warn', '--color', 'never',
], seen
with cargo_lease(exclusive=True):
    # The shared lease has been released and the caller's private target was never used.
    assert not Path(os.environ['CARGO_TARGET_DIR']).exists()
seen.clear()
with patch.dict(os.environ, PLANGRAPH_CARGO_TARGET_CAP_GB='0'), patch.object(p, 'run', run), patch.object(p, 'rust_commands', return_value=[['cargo', 'test']]):
    assert p.main(['--base', 'HEAD', '--fast']) == 1
assert not seen, 'over-cap preflight built anyway'
"#])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
