/// A non-login guest can find its locally installed helper and launch from its checkout.
#[test]
fn forwarded_clock_finds_the_home_install() {
    forward_fixture("home");
}

/// An env file changes PATH for the clock probe and the launch.
#[test]
fn forwarded_clock_uses_the_launch_env_file() {
    forward_fixture("env-file");
}

/// The final command refuses an old receiver before invoking its adapter.
#[test]
fn forwarded_clock_refuses_old_python_source() {
    forward_fixture("old");
}

/// The dispatcher settles the queued request after a probe fails, without asking the target.
#[test]
fn unsupported_forwarded_clock_never_launches_and_wait_returns() {
    forward_fixture("unsupported");
}

/// A second suitable host receives one launch after the first host fails its probe.
#[test]
fn a_failed_forwarded_clock_tries_the_next_host() {
    forward_fixture("fallback");
}

/// An unreadable probe takes the same prelaunch refusal path.
#[test]
fn unreadable_forwarded_clock_wait_returns() {
    forward_fixture("unreadable");
}

/// A lost reply retains the sent run identity and a usable timestamp.
#[test]
fn lost_forwarded_reply_can_be_listed() {
    forward_fixture("lost");
}

/// Use the real dispatcher, relay and step runner with a controlled SSH login environment.
fn forward_fixture(scenario: &str) {
    use pg_worker_core::executable_test_support::write_private_executable;

    let scripts = tempfile::tempdir().unwrap();
    let transport = scripts.path().join("transport");
    std::fs::create_dir(&transport).unwrap();
    write_private_executable(transport.join("ssh"), SSH);
    write_private_executable(transport.join("scp"), "#!/bin/sh\nexit 0\n");
    write_private_executable(scripts.path().join("python3"), WRITER);
    let mut python = super::test_python::command();
    let binary = super::test_python::cargo_binary("pg-spawnd").unwrap();
    let output = pg_worker_core::host_command::capture_with_environment(
        python
            .env_remove("PG_URL")
            .env_remove("PG_TOKEN_FILE")
            .args(["-c", FIXTURE])
            .arg(binary)
            .arg(scenario)
            .arg(scripts.path()),
        std::time::Duration::from_secs(30),
    )
    .unwrap();
    assert!(output.status.success(), "{output:?}");
}

const SSH: &str = r#"#!/bin/sh
set -eu
if [ "${FIXTURE_WAIT:-0}" = 1 ]; then
    printf '%s\n' unexpected > "$FIXTURE_ROOT/owner-query"
    exit 2
fi
export HOME="$FIXTURE_ROOT/$6"
export PATH="$HOME/tools"
unset PYTHONPATH
case "$7" in
    *'lane-admit --clock'*)
        if [ "$FIXTURE_SCENARIO" = unsupported ]; then exit 2; fi
        if [ "$FIXTURE_SCENARIO" = unreadable ]; then printf 'broken\n'; exit 0; fi
        ;;
esac
if [ "$FIXTURE_SCENARIO" = unreadable ] && [ "$6" = primary ] &&
   [ "${7#wsl.exe }" != "$7" ]; then
    IFS= read -r body
    case "$body" in *'"--clock"'*) printf 'broken\n'; exit 0;; esac
    printf '%s\n' "$body" | "$FIXTURE_BINARY" steps
elif [ "${7#wsl.exe }" != "$7" ]; then
    exec "$FIXTURE_BINARY" steps
else
    exec /bin/sh -c "$7"
fi
"#;

const WRITER: &str = r#"#!/bin/sh
set -eu
test "$PWD" = "$FIXTURE_CHECKOUT"
test "$1 $2" = '-m plangraph.spawner.cli'
printf '%s\n' "$HOME" >> "$FIXTURE_COUNT"
if [ "$FIXTURE_SCENARIO" = lost ]; then kill -KILL "$PPID"; exit 255; fi
printf '{"run_id":"%s","status":"running","run_kind":"native-codex","started":1,"cutoff":"%s"}\n' \
    "$PG_SPAWND_BATCH_RUN_ID" "$PG_SPAWND_BATCH_ADAPTER_UNTIL"
"#;

const FIXTURE: &str = r#"
import asyncio, json, os, shutil, subprocess, sys, tempfile
from contextlib import ExitStack
from pathlib import Path
from unittest.mock import patch
from plangraph.spawner import overflow, seat_spawn
from plangraph.spawner.service import SpawnService

binary = Path(sys.argv[1]).resolve()
scenario = sys.argv[2]
scripts = Path(sys.argv[3])
source = Path(overflow.__file__).resolve().parents[2]

def exercise(root, steps):
    checkout = root / 'checkout with spaces'
    checkout.mkdir()
    state = root / 'state'
    transport = scripts / 'transport'
    count = root / 'launches'
    launch_source = checkout / 'launch source'
    if scenario == 'old':
        module = launch_source / 'plangraph/spawner/overflow.py'
        module.parent.mkdir(parents=True)
        old = subprocess.run(['git', 'show', 'origin/main:src/plangraph/spawner/overflow.py'],
                             capture_output=True, encoding='utf-8', errors='replace')
        if old.returncode == 0 and 'PG_SPAWND_BATCH_RUN_ID' not in old.stdout:
            module.write_text(old.stdout)
        else:
            # Keep the old registration shape for shallow checkouts and after main advances.
            module.write_text("async def native_spawn(self, card, options):\n"
                              "    card = await asyncio.to_thread(lane_admit, self, card, options.get('prompt', ''))\n")
    else:
        launch_source.symlink_to(source, target_is_directory=True)

    hosts = {}
    for name in ['primary', 'secondary'] if scenario == 'fallback' else ['primary']:
        home = root / name
        tools = home / 'tools'
        install = home / ('env-bin' if scenario == 'env-file' else '.local/bin')
        tools.mkdir(parents=True)
        install.mkdir(parents=True)
        for tool in ['mktemp', 'rm', 'rmdir']:
            (tools / tool).symlink_to(shutil.which(tool))
        (tools / 'python3').symlink_to(scripts / 'python3')
        if not (name == 'primary' and scenario in ('unsupported', 'fallback')):
            (install / 'pg-spawnd').symlink_to(binary)
        target = dict(ssh=name, repo=str(checkout), spawner_src=launch_source.name)
        if scenario == 'env-file':
            env_file = home / 'launch env'
            env_file.write_text(f"PATH='{install}:{tools}'\n")
            target['env_file'] = str(env_file)
        if steps:
            target['wsl_distro'] = 'fixture'
        hosts[name] = target

    def decide(*args, **kwargs):
        rows = args[3]
        for name in hosts:
            if not rows[name].get('refusal'):
                return overflow.Decision(name, 'fixture placement')
        return overflow.Decision(None, '; '.join(row['refusal'] for row in rows.values()))

    env = dict(PATH=str(transport) + os.pathsep + os.environ['PATH'],
               FIXTURE_ROOT=str(root), FIXTURE_BINARY=str(binary), FIXTURE_SCENARIO=scenario,
               FIXTURE_CHECKOUT=str(checkout), FIXTURE_COUNT=str(count))
    service = SpawnService(state=state)
    service._save(dict(run_id='run-dated', role='implement', status='completed', started=1, ended=2))
    card = dict(run_kind='native-codex', repo=str(checkout), batch_steps={})
    stubs = dict(registry_caps={}, placement_config=dict(hosts=hosts),
                 placement_policy=('controller', True), local_development_refused=False,
                 host_config={'os': 'linux'}, native_writer_profile={}, local_writer_places=0,
                 local_limits=(1, 1), repos_public=True, ready_records={},
                 apply_worker_refusals={name: {'mem_available_mb': 9000, 'disk_free_gb': 30}
                                         for name in hosts},
                 worker_host_refusal=None, startup_refusal=None, native_placement=None,
                 writer_places=1, sandbox_refusal=None)
    with ExitStack() as stack:
        stack.enter_context(patch.dict(os.environ, env))
        stack.enter_context(patch('plangraph.fleet_snapshot._projection_binary', return_value=str(binary)))
        for name, value in stubs.items():
            stack.enter_context(patch.object(overflow, name, return_value=value))
        stack.enter_context(patch.object(overflow, 'decide', decide))
        stack.enter_context(patch.object(overflow, 'live_native_writers',
                                        side_effect=lambda _, verb: (0, 1) if verb == 'capacity' else 0))
        stack.enter_context(patch.object(seat_spawn, 'admit_writer_batch'))
        stack.enter_context(patch.object(seat_spawn, 'resources', return_value=(0, 9000)))
        options = {'prompt': 'Plan item: demo:ONE'}
        if scenario in ('unsupported', 'unreadable'):
            import time
            queued = dict(run_id='run-queued', status='queued', started=1, queued_until=time.time()+60)
            service._save(queued)
            options['_writer_queue'] = queued
        record = service.admit_spawn(options, card=card)

        if scenario == 'lost':
            assert count.read_text().splitlines() == [str(root / 'primary')]
            assert record['status'] == 'unknown' and record['receipt_outstanding'], record
            assert {row['run_id'] for row in service.ps()['runs']} == {record['run_id'], 'run-dated'}
        elif scenario in ('old', 'unsupported', 'unreadable'):
            assert not count.exists(), record
            assert record['status'] == 'refused' and bool(record.get('overflow_remote')) == (scenario == 'old'), record
            if scenario != 'old':
                assert record['run_id'] == 'run-queued', record
            with patch.object(service, 'refresh_result', side_effect=AssertionError('wait contacted the owner')):
                settled = asyncio.run(service.wait(record['run_id'], timeout=0))
            assert settled['status'] == 'refused' and settled['ended'] >= settled['started'] > 0, settled
            waited = subprocess.run([binary, '--state', state, 'wait', record['run_id'], '--timeout', '.25'],
                                    capture_output=True, timeout=2, env=dict(os.environ, FIXTURE_WAIT='1'))
            assert waited.returncode == 2, waited
            assert json.loads(waited.stdout)['ended'] == settled['ended'], waited
            assert not (root / 'owner-query').exists()
        else:
            expected = 'secondary' if scenario == 'fallback' else 'primary'
            assert record['status'] == 'running' and record['host'] == expected, record
            assert count.read_text().splitlines() == [str(root / expected)]
            assert len(record['cutoff'].split(':')) == 3, record

for steps in [False, True] if scenario != 'lost' else [False]:
    with tempfile.TemporaryDirectory() as directory:
        exercise(Path(directory), steps)
"#;
