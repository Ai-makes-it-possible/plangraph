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
