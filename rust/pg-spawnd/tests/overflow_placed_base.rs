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

#[test]
fn lane_adapter_only_gives_batch_registration_the_long_budget() {
    run_budget_fixture(
        r#"
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
import subprocess
from plangraph.spawner import overflow

with patch.object(subprocess, 'run', return_value=subprocess.CompletedProcess([], 0, '{}')) as run:
    for card, launch, expected in [
        ({}, {'record': {}}, 65),
        ({'batch_steps': []}, {'record': {}}, 65),
        ({'batch_steps': {}}, None, 65),
        ({'batch_steps': {}}, {'abort': {}}, 65),
        ({'batch_steps': {}}, {'record': {}}, 720),
    ]:
        overflow.lane_admit(SimpleNamespace(state=Path('/fixture/state')), card, '', launch)
        assert run.call_args.kwargs['timeout'] == expected, run.call_args
"#,
    );
}

/// Check the two entry points that supply the deadline used by the remote launch fixture.
#[test]
fn both_spawn_entry_points_bind_the_outer_batch_deadline() {
    let adapter = include_str!("../src/adapter.rs");
    let (_, run) = adapter.split_once("pub(crate) fn run_input(").unwrap();
    let cli = include_str!("../src/run_query_cli.rs");
    let (_, spawn) = cli.split_once("fn spawn(args:").unwrap();
    assert!(run.split("run_command_input(").next().unwrap().contains(
        "if spawn && timeout == crate::lane_admit::spawn_adapter_budget(true) {\n            bind_batch_deadline(&mut cmd, timeout);"
    ));
    assert!(spawn
        .split("adapter::run_command(")
        .next()
        .unwrap()
        .contains("if launch_budget == crate::lane_admit::spawn_adapter_budget(true) {\n        adapter::bind_batch_deadline(&mut cmd, launch_budget);"));
}

#[test]
fn remote_batch_launch_keeps_the_transport_open_past_registration() {
    run_budget_fixture(
        r#"
import json
import shlex
import subprocess
from unittest.mock import patch
import time
from plangraph.spawner import overflow

host = {'ssh': 'fixture-ssh', 'repo': '/fixture/repo', 'spawner_src': '/fixture/src',
        'state_dir': '/fixture/alternate-state'}
for card, expected, remaining in [({}, 165, 1), ({'batch_steps': {}}, 810, 1100), ({'batch_steps': {}}, None, 900)]:
    def transport(argv, *, timeout, **kwargs):
        if argv[0] == 'scp':
            return subprocess.CompletedProcess(argv, 0, '')
        command = argv[-1]
        if command == 'mktemp -d':
            assert timeout == 165
            return subprocess.CompletedProcess(argv, 0, '/fixture/staging')
        markers = [word for word in shlex.split(command) if word.startswith('PLANGRAPH_RECEIPT_')]
        if markers:
            assert timeout == expected, timeout
            assert '--state /fixture/alternate-state spawn' in command, command
            receipt = json.dumps({'run_id': 'run-fixture', 'status': 'running'})
            return subprocess.CompletedProcess(argv, 0, '\n'.join((markers[0], receipt, markers[1])))
        assert timeout == 165
        return subprocess.CompletedProcess(argv, 0, '')

    with patch.object(subprocess, 'run', transport), patch.object(overflow, 'card_commit', return_value=None), \
         patch.dict('os.environ', {'PG_SPAWND_BATCH_ADAPTER_UNTIL': str(time.time() + remaining)}):
        try:
            result = overflow.remote_spawn('fixture-host', host, card, 'fixture', [], automatic=True)
        except overflow.RemoteRefusal as refused:
            assert expected is None and 'no time for SSH' in str(refused), refused
        else:
            assert expected is not None and result['status'] == 'running', result
"#,
    );
}

fn run_budget_fixture(script: &str) {
    let mut python = test_python::command();
    assert!(test_python::use_cargo_binary(&mut python, "pg-spawnd"));
    let output = python.args(["-c", script]).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
