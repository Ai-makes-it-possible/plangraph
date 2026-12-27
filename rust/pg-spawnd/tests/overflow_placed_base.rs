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
            assert 58 < request['launch']['admission_until'] - time.monotonic() <= 61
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
             patch.object(time, 'time', return_value=time.time() - 3600), \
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
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path
from unittest.mock import patch
from plangraph.spawner import overflow, seat_spawn
from plangraph.spawner.base_fresh import ADMISSION_STARTED
from plangraph.spawner.service import SpawnService

def dispatch(card, must_queue):
    waited = []
    def sleep(_):
        waited.append(True)
        assert any(row['status'] == 'queued' for row in service.ps()['runs'])

    def decide(*args, **kwargs):
        if must_queue and not waited:
            return overflow.Decision(None, overflow.NO_WRITER_PLACE)
        return overflow.Decision('fixture-host', 'fixture placement')

    stubs = dict(registry_caps={}, placement_config=dict(hosts={'fixture-host': host}),
                 placement_policy=('fixture-local', False), local_development_refused=False,
                 native_writer_profile={}, local_writer_places=1, local_limits=(1, 1),
                 repos_public=True, ready_records={}, worker_host_refusal=None,
                 apply_worker_refusals={'fixture-host': {'mem_available_mb': 9000, 'disk_free_gb': 30}},
                 startup_refusal=None, writer_places=1, sandbox_refusal=None)
    with tempfile.TemporaryDirectory() as directory, ExitStack() as stack:
        service = SpawnService(state=Path(directory))
        for name, value in stubs.items():
            stack.enter_context(patch.object(overflow, name, return_value=value))
        stack.enter_context(patch.object(overflow, 'decide', decide))
        stack.enter_context(patch.object(overflow, 'read_readiness', side_effect=FileNotFoundError))
        stack.enter_context(patch.object(overflow, 'native_queue_card', return_value=card))
        stack.enter_context(patch.object(overflow, 'live_native_writers', side_effect=lambda request, verb:
            1 if verb == 'limit' else (0 if 'occupancy' in request else 1, 1)))
        stack.enter_context(patch.object(seat_spawn, 'admit_writer_batch'))
        stack.enter_context(patch.object(seat_spawn, 'resources', return_value=(0, 9000)))
        stack.enter_context(patch.object(seat_spawn, 'admission_window', return_value=30))
        stack.enter_context(patch.object(seat_spawn, '_sleep', sleep))
        result = seat_spawn.admit(service, {'prompt': 'Plan item: demo:ONE'}, card=card)
    assert bool(waited) == must_queue
    return result

host = {'ssh': 'fixture-ssh', 'repo': '/fixture/repo', 'spawner_src': '/fixture/src',
        'state_dir': '/fixture/alternate-state'}
run = subprocess.run
for pins, os_name, forwarded, queue in [({}, 'linux', False, None),
    ({'batch_steps': {}, 'claim_epochs': {'demo:ONE': 7}}, 'linux', False, None),
    ({'batch_steps': {}}, 'macos', False, None), ({'batch_steps': {}}, 'linux', True, None),
    ({'batch_steps': {}}, 'linux', True, False), ({'batch_steps': {}}, 'linux', True, True)]:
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
            remaining = float(env['PG_SPAWND_BATCH_ADAPTER_UNTIL'])
            expected = 180 if queue else 30
            assert expected - 2 < remaining <= expected + 1, (queue, remaining)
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
            if queue is None:
                with patch.object(time, 'time', side_effect=AssertionError('forwarding read the wall clock')):
                    result = overflow.remote_spawn('fixture-host', host, card, 'fixture', [], automatic=True)
            else:
                result = dispatch(card, queue)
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

/// List a real lost SSH reply beside a dated run through Python admission and ps.
#[cfg(target_os = "linux")]
#[test]
fn lost_forwarded_reply_can_be_listed() {
    forward_receipt_fixture("lost");
}

/// A target without the clock verb must never see a launch and its receipt settles locally.
#[cfg(target_os = "linux")]
#[test]
fn unsupported_forwarded_clock_never_launches_and_wait_returns() {
    forward_receipt_fixture("unsupported");
}

/// A failed probe yields a terminal receipt that a Python waiter can read immediately.
#[cfg(target_os = "linux")]
#[test]
fn unreadable_forwarded_clock_wait_returns() {
    forward_receipt_fixture("unreadable");
}

/// Exercise the Rust relay and Python dispatcher together with only the transport scripted.
#[cfg(target_os = "linux")]
fn forward_receipt_fixture(scenario: &str) {
    let state = tempfile::tempdir().unwrap();
    pg_worker_core::executable_test_support::write_script(
        state.path(),
        "ssh",
        r#"#!/bin/sh
case "$7" in
    'cat '*|'pg-spawnd lane-admit --clock')
        if [ "$FIXTURE_SCENARIO" = unreadable ]; then printf 'broken\n'; exit 0; fi;;
esac
case "$7" in
    'cat '*) exec sh -c "$7";;
    'pg-spawnd lane-admit --clock')
        if [ "$FIXTURE_SCENARIO" = unsupported ]; then exit 2; fi
        exec sh -c "$7";;
    *fixture-launch) touch "$FIXTURE_STATE/launched";;
esac
exit 255
"#,
    );
    let mut python = test_python::command();
    assert!(test_python::use_cargo_binary(&mut python, "pg-spawnd"));
    let output = pg_worker_core::host_command::capture_with_environment(
        python.args(["-c", r#"
import asyncio, json, os, pathlib, subprocess, sys
from contextlib import ExitStack
from unittest.mock import patch
from plangraph.spawner import overflow, seat_spawn
from plangraph.spawner.service import SpawnService

state = pathlib.Path(sys.argv[1])
scenario = sys.argv[2]
env = dict(os.environ, PATH=str(state) + os.pathsep + os.environ['PATH'],
           FIXTURE_STATE=str(state), FIXTURE_SCENARIO=scenario)
request = dict(alias='fixture', command='PG_SPAWND_BATCH_ADAPTER_UNTIL=90 fixture-launch',
               step=dict(env=dict(PG_SPAWND_BATCH_RUN_ID='run-forwarded', PG_SPAWND_BATCH_ADAPTER_UNTIL='90'),
                         receipt=dict(begin='BEGIN', end='END')))
reply = subprocess.run(['pg-spawnd', 'lane-admit', '--forward'], input=json.dumps(request),
                       capture_output=True, text=True, check=True, env=env)
receipt = json.loads(reply.stdout.splitlines()[1])
service = SpawnService(state=state)
service._save(dict(run_id='run-dated', role='implement', status='completed', started=1, ended=2))
card = dict(run_kind='native-codex', repo='/fixture/repo', batch_steps={})
stubs = dict(registry_caps={}, placement_config=dict(hosts={'fixture': {}}),
             placement_policy=('controller', True), local_development_refused=False,
             host_config={}, native_writer_profile={}, local_writer_places=0,
             local_limits=(1, 1), repos_public=True, ready_records={},
             apply_worker_refusals={'fixture': {'mem_available_mb': 9000, 'disk_free_gb': 30}},
             worker_host_refusal=None, decide=overflow.Decision('fixture', 'fixture placement'),
             startup_refusal=None, writer_places=1, sandbox_refusal=None, remote_spawn=receipt)
with ExitStack() as stack:
    for name, value in stubs.items():
        stack.enter_context(patch.object(overflow, name, return_value=value))
    stack.enter_context(patch.object(overflow, 'live_native_writers',
                                    side_effect=lambda _, verb: (0, 1) if verb == 'capacity' else 0))
    stack.enter_context(patch.object(seat_spawn, 'admit_writer_batch'))
    stack.enter_context(patch.object(seat_spawn, 'resources', return_value=(0, 9000)))
    record = service.admit_spawn({'prompt': 'Plan item: demo:ONE'}, card=card)

if scenario == 'lost':
    assert (state / 'launched').is_file()
    assert record['status'] == 'unknown' and record['receipt_outstanding'], record
    assert {row['run_id'] for row in service.ps()['runs']} == {'run-forwarded', 'run-dated'}
else:
    assert not (state / 'launched').exists()
    with patch.object(service, 'refresh_result', side_effect=AssertionError('wait contacted the owner')):
        settled = asyncio.run(service.wait('run-forwarded', timeout=0))
    assert settled['status'] == 'failed' and settled['ended'] >= settled['started'] > 0, settled
    if scenario == 'unsupported':
        assert 'the target cannot bound a forwarded start' in settled['error'], settled
"#]).arg(state.path()).arg(scenario),
        std::time::Duration::from_secs(20),
    )
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
