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

/// Refuse outbound, pinned and incoming batch cards before transport or lane admission.
#[cfg(target_os = "linux")]
#[test]
fn batch_cards_start_only_on_the_calling_computer() {
    use pg_worker_core::executable_test_support::write_private_executable;

    let tools = tempfile::tempdir().unwrap();
    for name in ["pg", "curl"] {
        write_private_executable(
            tools.path().join(name),
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$FIXTURE_KEEPER_CALLS\"\nexit 1\n",
        );
    }
    run_budget_fixture(
        r#"
import asyncio, json, os, subprocess, sys, tempfile, time
from contextlib import ExitStack
from pathlib import Path
from unittest.mock import patch
from plangraph.routing_errors import SpawnRefused
from plangraph.spawner import overflow, seat_spawn
from plangraph.spawner.service import SpawnService

run = subprocess.run

async def inline(function, *args, **kwargs):
    return function(*args, **kwargs)

for scenario in ('placement', 'pinned', 'incoming', 'queued'):
    with tempfile.TemporaryDirectory() as directory, ExitStack() as patches:
        root = Path(directory)
        service = SpawnService(state=root / 'state')
        card = dict(run_kind='native-codex', repo=directory, batch_steps={})
        local, target = 'fixture-local', 'fixture-target'
        calls_path = root / 'keeper-calls'
        token = root / 'token'
        token.write_text('fixture-token')
        env = dict(PLANGRAPH_HOST_NAME=local, PLANGRAPH_PLACED_HOST='', PLANGRAPH_PLACEMENT_REASON='',
                   PG_URL='http://127.0.0.1', PG_TOKEN_FILE=str(token),
                   FIXTURE_KEEPER_CALLS=str(calls_path), XDG_CONFIG_HOME=str(root / 'config'),
                   PATH=sys.argv[1] + os.pathsep + os.environ['PATH'])
        if scenario == 'pinned':
            card['host'] = target
        if scenario == 'incoming':
            env.update(PLANGRAPH_PLACED_HOST=local, PLANGRAPH_PLACEMENT_REASON='registry placement')
        patches.enter_context(patch.dict(os.environ, env))
        calls = dict(transport=0, lane_or_claim=0, placement=0)

        def transport(argv, **kwargs):
            if argv[0] in ('ssh', 'scp'):
                calls['transport'] += 1
                raise AssertionError(argv)
            if 'lane-admit' in argv and 'placement' not in json.loads(kwargs['input']):
                calls['lane_or_claim'] += 1
            return run(argv, **kwargs)

        def decide(*args, **kwargs):
            calls['placement'] += 1
            assert calls['placement'] == 1, calls
            return overflow.Decision(target, 'fixture placement')

        rows = {name: {'mem_available_mb': 9000, 'disk_free_gb': 30, 'ssh': name,
                       'repo': directory, 'spawner_src': directory}
                for name in (target, 'fixture-other')}
        stubs = dict(registry_caps={}, placement_config=dict(hosts=rows),
                     placement_policy=(local, True), local_development_refused=False,
                     host_config={'os': 'linux'}, native_writer_profile={}, local_writer_places=0,
                     local_limits=(1, 1), repos_public=True, ready_records=rows,
                     apply_worker_refusals=rows, worker_host_refusal=None, startup_refusal=None,
                     readiness_leg_refusal=None, writer_places=1, sandbox_refusal=None)
        for name, value in stubs.items():
            patches.enter_context(patch.object(overflow, name, return_value=value))
        patches.enter_context(patch.object(overflow, 'decide', decide))
        patches.enter_context(patch.object(overflow, 'live_native_writers',
                              side_effect=lambda _, verb: (0, 1) if verb == 'capacity' else 0))
        patches.enter_context(patch.object(seat_spawn, 'resources', return_value=(0, 9000)))
        patches.enter_context(patch.object(subprocess, 'run', transport))
        patches.enter_context(patch.object(asyncio, 'to_thread', inline))
        if scenario == 'queued':
            queued = dict(run_id='run-queued', status='queued', role='implement', started=time.time())
            service._save(queued)
            admit = service.admit_spawn
            def resume_admission(options, *, card):
                options['_writer_queue'] = queued
                return admit(options, card=card)
            patches.enter_context(patch.object(service, 'admit_spawn', resume_admission))
        try:
            asyncio.run(service.spawn(card, 'Plan item: demo:ONE'))
        except SpawnRefused as error:
            expected = local if scenario == 'incoming' else target
            assert local in str(error) and f'start it on {expected}' in str(error), str(error)
        else:
            raise AssertionError(f'{scenario} started')
        assert calls == dict(transport=0, lane_or_claim=0, placement=int(scenario in ('placement', 'queued'))), calls
        keeper_calls = calls_path.read_text().splitlines() if calls_path.exists() else []
        assert len(keeper_calls) == 0, keeper_calls
        assert not list(service.state.glob('runs/*/chain/admission.json'))
        assert not list(service.state.glob('runs/*/native-request.json'))
        rows = [row for row in service.state.glob('runs/*/record.json') if row.parent.name != 'run-queued']
        assert len(rows) == 1, rows
        saved = service.result(rows[0].parent.name)
        assert saved['status'] == 'refused' and saved['ended'] >= saved['started'], saved
        if scenario == 'queued':
            receipt = service.result('run-queued')
            assert receipt['status'] == 'completed' and receipt['child_run_id'] == saved['run_id'], receipt
"#,
        &[tools.path().as_os_str()],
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
                assert request['start'] is True and 'launch' not in request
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
        &[],
    );
}

/// Run the Python launch boundary with the corresponding Cargo binary.
fn run_budget_fixture(script: &str, args: &[&std::ffi::OsStr]) {
    let mut python = test_python::command();
    assert!(test_python::use_cargo_binary(&mut python, "pg-spawnd"));
    let output = pg_worker_core::host_command::capture_with_environment(
        python
            .env_remove("PG_URL")
            .env_remove("PG_TOKEN_FILE")
            .args(["-c", script])
            .args(args),
        std::time::Duration::from_secs(20),
    )
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
