#[path = "../../test_support/python.rs"]
mod test_python;

/// Native fallback failures are refused by the public remote-spawn boundary before staging any card.
#[test]
fn remote_spawn_refuses_fallback_exit_and_timeout() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let result = test_python::command()
        .current_dir(root)
        .args(["-c", REFUSE_FAILED_FALLBACK])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
}

const REFUSE_FAILED_FALLBACK: &str = r#"
import subprocess
from types import SimpleNamespace
from unittest.mock import patch
from plangraph.spawner import overflow

for failure in (subprocess.CalledProcessError(2, 'plangraph'),
                subprocess.TimeoutExpired('plangraph', 10)):
    calls = []
    def launch(argv, **kwargs):
        calls.append(argv)
        if argv[0] == 'plangraph':
            assert argv[1] == 'overflow-fallback-placement'
            raise failure
        if argv[0] == 'ssh' and argv[-1] == 'mktemp -d':
            return SimpleNamespace(stdout='/fixture/staging\n', returncode=0)
        assert argv[0] == 'ssh' and 'rmdir' in argv[-1], argv
        return SimpleNamespace(stdout='', returncode=0)

    with patch.object(overflow, 'target_checkout', return_value='/fixture/checkout'), \
         patch.object(overflow, 'native_placement', return_value=None), \
         patch.object(overflow.subprocess, 'run', side_effect=launch):
        try:
            overflow.remote_spawn('fixture', {'ssh': 'fixture', 'registry': True},
                                  {}, 'fixture', [], automatic=True, checkout_head='a' * 40)
        except overflow.RemoteRefusal as exc:
            assert str(exc) == 'remote preparation failed before launch', exc
        else:
            raise AssertionError('fallback failure was accepted')
    assert [argv[0] for argv in calls] == ['ssh', 'plangraph', 'ssh'], calls
"#;
