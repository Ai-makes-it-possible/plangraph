#[path = "../../test_support/python.rs"]
mod test_python;

/// Exercise both remote spawn paths that have a checkout head without a transfer ref.
#[test]
fn remote_spawn_pins_the_checkout_head_without_a_placement_ref() {
    let mut python = test_python::command();
    assert!(test_python::use_cargo_binary(&mut python, "pg-spawnd"));
    let output = python
        .args([
            "-c",
            r#"
import json
import shlex
import subprocess
from unittest.mock import patch
from plangraph.spawner import overflow, prompt_input

head = 'a' * 40
ref = overflow.PLACEMENT_BRANCHES + 'b' * 32
host = {'ssh': 'fixture-ssh', 'repo': '/fixture/repo', 'spawner_src': '/fixture/src'}
run = subprocess.run

for diff, placement, expected in [
    ({'repo': '/fixture/source', 'base': 'c' * 40, 'head': head}, None, head),
    (None, None, head),
    (None, {'ref': ref, 'sha': head, 'staged': None}, ref),
]:
    def transport(argv, **kwargs):
        if argv[0] == 'scp':
            return subprocess.CompletedProcess(argv, 0, '')
        if argv[0] != 'ssh':
            return run(argv, **kwargs)
        command = argv[-1]
        if command == 'mktemp -d':
            return subprocess.CompletedProcess(argv, 0, '/fixture/staging')
        markers = [word for word in shlex.split(command) if word.startswith('PLANGRAPH_RECEIPT_')]
        if markers:
            assert f'PLANGRAPH_PLACED_BASE={expected}' in command, command
            receipt = json.dumps({'run_id': 'run-fixture', 'status': 'running'})
            return subprocess.CompletedProcess(argv, 0, '\n'.join((markers[0], receipt, markers[1])))
        return subprocess.CompletedProcess(argv, 0, head)

    card = {'repo': '/fixture/source', **({'diff_ref': diff} if diff else {})}
    with patch.object(overflow, 'native_placement', return_value=placement), \
         patch.object(prompt_input, 'review_transfer_steps', return_value=([], [])), \
         patch.object(prompt_input, 'placement_transfer_steps', return_value=([], [])), \
         patch.object(subprocess, 'run', transport):
        result = overflow.remote_spawn('fixture-host', host, card, 'fixture', [],
                                       automatic=True, checkout_head=head)
        assert result['status'] == 'running', result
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
