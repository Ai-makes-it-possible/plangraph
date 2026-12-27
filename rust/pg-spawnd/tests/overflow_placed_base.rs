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

/// Observe the two launch modes through the real Python launch boundary.
#[cfg(target_os = "linux")]
#[test]
fn ordinary_and_supplied_cards_use_the_main_python_registration() {
    run_budget_fixture(
        r#"
import asyncio
import json
import subprocess
import tempfile
import time
from pathlib import Path
from unittest.mock import AsyncMock, patch
from plangraph.spawner import overflow
from plangraph.spawner.base_fresh import ADMISSION_STARTED
from plangraph.spawner.service import SpawnService

class Stopped(Exception):
    pass

async def dispatch(state, pins, registered):
    service = SpawnService(state=state)
    reported = []
    service._report_writer_queue = reported.append
    card = dict(run_kind='native-codex', repo=str(state), **pins)
    probe = AsyncMock(returncode=0)
    probe.communicate.return_value = (b'{"tool_path":"fixture","resolved_tools":{},"sandbox_ok":true}', b'')
    run = subprocess.run
    seen = []
    scheduled = []
    async def inline(function, *args, **kwargs):
        scheduled.append(function)
        return function(*args, **kwargs)

    def launch(argv, **kwargs):
        if 'lane-admit' in argv:
            if kwargs.get('timeout') == 60:
                request = json.loads(kwargs['input'])
                assert 'launch' not in request
                request['card'].update(item_key='demo:ONE', item_keys=['demo:ONE'], lane_admitted=True)
                seen.append('check')
                return subprocess.CompletedProcess(argv, 0, json.dumps(request['card']).encode(), b'')
            request = json.loads(kwargs['input'])
            assert registered and request['launch']['start']
            assert 58 < request['launch']['admission_until'] - time.time() <= 61
            seen.append('registration')
            record = request['launch']['record']
            return subprocess.CompletedProcess(argv, 0, json.dumps({'registration': [record, True]}), '')
        return run(argv, **kwargs)

    def inspect(request, verb):
        if verb == 'capacity':
            assert (state / 'native-writer-admission.lock').is_file()
            return 0, 1
        assert verb == 'record'
        return dict(writer_places=1)

    token = ADMISSION_STARTED.set(time.monotonic() - 120)
    try:
        with patch.object(subprocess, 'run', launch), \
             patch('asyncio.to_thread', inline), \
             patch('plangraph.spawner.host_ready.cargo_child_env', lambda env: env), \
             patch.object(overflow, 'native_writer_profile', return_value={'writer_places': 1}), \
             patch.object(overflow, 'live_native_writers', inspect), \
             patch('asyncio.create_subprocess_exec', side_effect=[probe, Stopped()]):
            try:
                await overflow.native_spawn(service, card, dict(prompt='Plan item: demo:ONE', wait_seconds=0))
            except Stopped:
                assert not registered
    finally:
        ADMISSION_STARTED.reset(token)
    assert (launch in scheduled, bool(reported)) == (registered, False)
    assert seen == (['registration'] if registered else ['check'])
    records = list(state.glob('runs/*/record.json'))
    if registered:
        assert not records
        return
    path, = records
    row = json.loads(path.read_text())
    assert row['item_key'] == 'demo:ONE'
    assert row['writer_places'] == 1 and row['status'] == 'running' and row['run_kind'] == 'native-codex'
    assert 'registration_starter_pid' not in row and 'wait_cmd' not in row
    request = json.loads(path.with_name('native-request.json').read_text())
    assert request['card']['lane_admitted'] and request['prompt'] == 'Plan item: demo:ONE'
    assert not list(path.parent.glob('chain/*')) and not list(path.parent.glob('*claim*.json'))

for pins, registered in [({}, False), ({'batch_steps': {}, 'claim_epochs': {'demo:ONE': 7}}, False),
                         ({'batch_steps': {}}, True)]:
    with tempfile.TemporaryDirectory() as directory:
        asyncio.run(dispatch(Path(directory), pins, registered))
"#,
    );
}

/// Preserve the original SSH budget on ordinary forwarding and hand the batch cutoff to Rust.
#[test]
fn only_forwarded_linux_batch_registration_uses_the_caller_cutoff() {
    run_budget_fixture(
        r#"
import json
import shlex
import subprocess
from unittest.mock import patch
import time
from plangraph.spawner import overflow
from plangraph.spawner.base_fresh import ADMISSION_STARTED

host = {'ssh': 'fixture-ssh', 'repo': '/fixture/repo', 'spawner_src': '/fixture/src',
        'state_dir': '/fixture/alternate-state'}
run = subprocess.run
for pins, os_name, forwarded in [({}, 'linux', False), ({'batch_steps': {}, 'claim_epochs': {'demo:ONE': 7}}, 'linux', False),
                                 ({'batch_steps': {}}, 'macos', False), ({'batch_steps': {}}, 'linux', True)]:
    card = dict(run_kind='native-codex', repo='/fixture/repo', **pins)
    relay = []
    def transport(argv, **kwargs):
        if argv[0] == 'scp':
            return subprocess.CompletedProcess(argv, 0, '')
        if argv[1:] == ['lane-admit', '--forward']:
            request = json.loads(kwargs['input'])
            step = request['step']
            if 'receipt' not in step:
                return subprocess.CompletedProcess(argv, 0, '')
            relay.append(request)
            assert ' --state /fixture/alternate-state spawn ' in request['command']
            env = step['env']
            assert 28 < float(env['PG_SPAWND_BATCH_ADAPTER_UNTIL']) - time.time() <= 31
            record = json.dumps(dict(run_id=env['PG_SPAWND_BATCH_RUN_ID'], status='unknown'))
            return subprocess.CompletedProcess(argv, 0, '\n'.join([step['receipt']['begin'], record, step['receipt']['end']]))
        if argv[0] != 'ssh':
            return run(argv, **kwargs)
        command = argv[-1]
        assert kwargs['timeout'] == 165
        if command == 'mktemp -d':
            return subprocess.CompletedProcess(argv, 0, '/fixture/staging')
        markers = [word for word in shlex.split(command) if word.startswith('PLANGRAPH_RECEIPT_')]
        if markers:
            assert not forwarded
            assert '--state /fixture/alternate-state spawn' in command
            receipt = json.dumps({'run_id': 'run-fixture', 'status': 'running'})
            return subprocess.CompletedProcess(argv, 0, '\n'.join((markers[0], receipt, markers[1])))
        return subprocess.CompletedProcess(argv, 0, '')

    token = ADMISSION_STARTED.set(time.monotonic() - 150)
    try:
        with patch.object(subprocess, 'run', transport), \
             patch.object(overflow, 'host_config', return_value={'os': os_name}), \
             patch.object(overflow, 'native_placement', return_value=None):
            result = overflow.remote_spawn('fixture-host', host, card, 'fixture', [], automatic=True)
            assert bool(relay) == forwarded
            if forwarded:
                assert result['run_id'] == relay[0]['step']['env']['PG_SPAWND_BATCH_RUN_ID']
            else:
                assert result['run_id'] == 'run-fixture'
    finally:
        ADMISSION_STARTED.reset(token)
"#,
    );
}

/// The adapter reports a sandbox refusal before Rust registration and rechecks a queued retry.
#[test]
fn placed_launch_refusals_reach_requeue() {
    let overflow = include_str!("../../../src/plangraph/spawner/overflow.py");
    let (queue, launch) = overflow
        .split_once("def native_queue_card(")
        .unwrap()
        .1
        .split_once("async def native_spawn(")
        .unwrap();
    let registration = launch.find("launched = await asyncio.to_thread").unwrap();
    for refusal in [
        "if probe.returncode:",
        "return self.save_refusal(SpawnRefused(reason)",
    ] {
        assert!(launch.find(refusal).unwrap() < registration);
    }
    assert!(queue.contains("return lane_admit(service, card, options.get('prompt', ''))"));
    let dispatch = include_str!("../../../src/plangraph/spawner/seat_spawn.py");
    let requeue = dispatch
        .split_once("except WriterPlaceUnavailable as exc:")
        .unwrap()
        .1;
    let readmit = requeue
        .find("self.admit_spawn, options, card=card")
        .unwrap();
    assert!(readmit < requeue.find("if queued :=").unwrap());
}

fn run_budget_fixture(script: &str) {
    let mut python = test_python::command();
    assert!(test_python::use_cargo_binary(&mut python, "pg-spawnd"));
    let output = pg_worker_core::host_command::capture_with_environment(
        python
            .env_remove("PG_URL")
            .env_remove("PG_TOKEN_FILE")
            .args(["-c", script]),
        std::time::Duration::from_secs(20),
    )
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
