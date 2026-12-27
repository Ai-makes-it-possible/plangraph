//! Review placement from the three-host registry and review bundles on the receiving host.

use crate::test_python;

/// Place a registry-backed review using the projection from the checkout under test.
#[test]
fn registry_places_a_review_without_cwd_and_records_the_memory_reason() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bin = tempfile::tempdir().unwrap();
    let spawnd = test_python::cargo_binary("pg-spawnd").unwrap();
    let write_script = pg_worker_core::executable_test_support::write_script;
    write_script(
        bin.path(),
        "ssh",
        "#!/bin/sh\nfor host do :; done\nexec cat \"$HOME/$host.json\"\n",
    );
    write_script(
        bin.path(),
        "pg-spawnd",
        "#!/bin/sh\nif [ \"$1\" = probe ]; then exec cat \"$HOME/local.json\"; fi\nexec \"$FIXTURE_REAL_SPAWND\" \"$@\"\n",
    );
    let mut command = test_python::command();
    assert!(test_python::use_cargo_binary(&mut command, "pg-spawnd"));
    let output = command
        .current_dir(&root)
        .env("FIXTURE_BIN", bin.path())
        .env("FIXTURE_REAL_SPAWND", spawnd)
        .env("PYTHONPATH", root.join("src"))
        .args(["-c", r#"
from datetime import datetime, timezone
import json, os, pathlib, tempfile
from unittest.mock import patch
from plangraph.spawner import overflow, seat_spawn, host_ready
from plangraph.spawner.service import SpawnService

with tempfile.TemporaryDirectory() as directory:
    root = pathlib.Path(directory)
    config = root / 'config' / 'plangraph'
    config.mkdir(parents=True)
    ready = root / '.local/state/plangraph/host-ready'
    ready.mkdir(parents=True)
    live_ready = root / 'state/host-ready'
    live_ready.mkdir(parents=True)
    checkout = str(root / 'public')
    hosts = []
    for name, free, floor in [('local', 30000, 3000), ('worker', 19000, 12000), ('windows-hop', 15000, 4000)]:
        hosts.append(dict(id=name, aliases=[], transport='local' if name == 'local' else 'ssh', os='linux',
            placement_fallback=name == 'local', state_dir='/state', roles=['implement', 'review'],
            repos={'plangraph': dict(root=checkout if name == 'local' else '/repo/' + name,
                  worktrees_root='/work', remote='origin', import_roots=[], cache_env={})},
            remote_placement=True, caps=dict(mem_floor_mb=floor, max_runs=8, max_writers=8,
                  max_seats=8, max_sessions=8), session_mb=1024,
            warmup=dict(warmup_s=120, ramp_mb={'implement': 1024, 'review': 512, 'session': 1024})))
        now = datetime.now(timezone.utc)
        row = dict(host=name, mem_available_mb=free, live_runs=0, disk_free_gb=20,
                   ok=True, checked_at=now.isoformat(), sandbox_ok=True, tokens_ok=True,
                   tools_ok=True, trust_ok=True, keeper_ok=True, run_root_ok=True, target_dir_ok=True)
        for directory_path in (ready, live_ready):
            (directory_path / (name + '.json')).write_text(json.dumps(row))
        probe = dict(host_id=name, ts_ms=int(now.timestamp() * 1000), os='linux', cpus=4,
            load1=0, load5=0, mem_total_mb=32768, mem_available_mb=free, swap_total_mb=0,
            swap_free_mb=0, swap_in_pages_per_s=0, psi_mem_avg10=0,
            work_free_bytes=80 << 30, work_drive='/work', cargo_tools_ok=True,
            release=dict(launch_protocol=1, run_record_schema=1, placement_record_schema=1,
                         activation='active', installed_at=int(now.timestamp()), behind_main=0))
        (root / (name + '.json')).write_text(json.dumps(probe))
    hosts[2]['wsl_distro'] = 'Ubuntu'
    hosts[2]['ssh_target'] = 'windows-hop'
    (config / 'hosts.json').write_text(json.dumps(dict(version=1, self='local',
        hosts=hosts, public_repos=['plangraph'])))
    (config / 'overflow-hosts.json').write_text(json.dumps({'hosts': {'unregistered': {}}}))
    run = dict(run_id='run-review', role='review', status='running')
    with patch.dict(os.environ, HOME=directory, USERPROFILE=directory, XDG_CONFIG_HOME=str(config.parent),
                    PATH=os.environ['FIXTURE_BIN'] + os.pathsep + os.environ['PATH'],
                    PLANGRAPH_HOST_NAME='local'), patch.object(seat_spawn, 'resources', return_value=(0, 30000)), (
            patch.object(host_ready, 'local_disk_admission', return_value=(None, None))) as disk, (
            patch.object(overflow, 'remote_spawn', return_value=run)) as spawn:
        service = SpawnService(state=root / 'state')
        card = {'diff_ref': {'repo': checkout, 'base': 'abc', 'head': 'def'}}
        record = service.admit_spawn({'role': 'review', 'prompt': 'fixture'}, card=card)
        disk.assert_called_once_with(pathlib.Path(checkout).resolve(), service, 'review', movable=False)
        assert spawn.call_args, record
        host, route, sent, *_ = spawn.call_args.args
        assert host == 'windows-hop' and route['wsl_distro'] == 'Ubuntu', spawn.call_args
        assert sent == card and 'cwd' not in sent, sent
        persisted = service.result(record['run_id'])
        placement = persisted['placement']
        assert placement['host'] == host and placement['free_mb'] == 15000, persisted
        assert placement['reason'].startswith('admitted: 10488 MiB after demand; '), persisted
"#])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Transfer the exact review head and verify live placement on the receiving host.
#[cfg(unix)]
#[test]
fn repository_review_overflow_launches_at_the_unpublished_head() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let folder = tempfile::tempdir().unwrap();
    let mut python = test_python::command();
    assert!(test_python::use_cargo_binary(&mut python, "pg-spawnd"));
    let spawnd = test_python::cargo_binary("pg-spawnd").unwrap();
    let now = pg_worker_core::fleet_collect::now();
    let ready = folder.path().join(".local/state/plangraph/host-ready");
    std::fs::create_dir_all(&ready).unwrap();
    let report = serde_json::json!({"host":"worker", "ok":true, "checked_at":now,
        "sandbox_ok":true, "tokens_ok":true, "tools_ok":true, "run_root_ok":true,
        "target_dir_ok":true});
    std::fs::write(ready.join("worker.json"), report.to_string()).unwrap();
    let probe = serde_json::json!({"host_id":"worker", "ts_ms":0, "os":"linux", "cpus":4,
        "load1":0, "load5":0, "mem_total_mb":32768, "mem_available_mb":30000,
        "swap_total_mb":0, "swap_free_mb":0, "swap_in_pages_per_s":0, "psi_mem_avg10":0,
        "work_free_bytes":80_u64 << 30, "cargo_free_bytes":80_u64 << 30, "cargo_tools_ok":true,
        "release":{"launch_protocol":1, "run_record_schema":1, "placement_record_schema":1,
                   "activation":"active", "installed_at":now, "behind_main":0}});
    std::fs::write(folder.path().join("worker-probe.json"), probe.to_string()).unwrap();
    pg_worker_core::executable_test_support::write_script(
        folder.path(),
        "pg-spawnd",
        r#"#!/bin/sh
if [ "$1" = probe ]; then
    exec sed "s/\"ts_ms\":0/\"ts_ms\":$(date +%s)000/" "$HOME/worker-probe.json"
fi
exec "$PG_FIXTURE_REAL_SPAWND" "$@"
"#,
    );
    let executable = python.get_program().to_string_lossy();
    let script = r#"from pathlib import Path
import asyncio, json, os, subprocess, sys
if sys.argv[1:2] == ["-c"]:
    os.execv(sys.executable, [sys.executable, *sys.argv[1:]])
from unittest.mock import patch
from plangraph.planner.legs import DEFAULT_LEGS
from plangraph.planner.routing import SpawnPlan
from plangraph.spawner import host_ready, overflow, seat_spawn
from plangraph.spawner.prompt_input import checkout_env
from plangraph.spawner.runner import JobInfo
from plangraph.spawner.service import SpawnService

args = sys.argv
card = json.loads(Path(args[args.index('--card') + 1][1:]).read_text())
diff = card['diff_ref']
receiver = Path.cwd()
assert Path(diff['repo']) == receiver
assert os.environ['PLANGRAPH_PLACED_HOST'] == os.environ['PLANGRAPH_HOST_NAME'] == 'worker'
service = SpawnService(state=receiver.parent / 'worker-state')
service.runner.default_cwd = str(receiver)
leg = next(leg for leg in DEFAULT_LEGS if leg.id == 'opencode-go-deepseek-v4-flash')

async def prepare(*args, **kwargs):
    return 'fixture'

async def launch(chosen, cwd, **options):
    assert Path(cwd).is_relative_to(service.state) and Path(cwd) != receiver
    def git(*args):
        return subprocess.check_output(['git', *args], cwd=cwd, env=checkout_env(), text=True).strip()
    assert git('rev-parse', 'HEAD') == diff['head']
    assert git('remote') == ''
    assert (Path(cwd) / 'change.txt').read_text() == 'reviewed exactly'
    return JobInfo('fixture', 'completed', 'review', chosen.model, role='review', exit_code=0,
                   cwd=cwd, stdout='FILES READ: change.txt\nVERDICT: ACCEPT\n')

registry = {'self': 'worker', 'hosts': [{'id': 'worker', 'caps': {'mem_floor_mb': 3000},
            'warmup': {'ramp_mb': {'review': 512}}}]}
with (
    patch.object(overflow, 'registry_caps', return_value=registry),
    patch.object(overflow, 'placement_config', return_value={'registry': True, 'hosts': {}}),
    patch.object(seat_spawn, 'resources', return_value=(0, 30000)),
    patch.object(host_ready, 'local_disk_admission', return_value=(None, None)),
    patch.object(service, '_annotate_spawn', return_value=None),
    patch.object(service, '_prepare_leg_prompt', prepare),
    patch.object(service, '_continue_writer', prepare),
    patch.object(service.runner, 'spawn', launch),
):
    result = asyncio.run(service.spawn(card=card, role='review', prompt='fixture',
        writer_families=('openai',), _plan=SpawnPlan((leg,), (), 'fixture', (), ()), wait_seconds=None))
if result['status'] == 'completed':
    assert result['head_sha'] == diff['head'] and result['host'] == 'worker', result
    assert result['cwd'] == result['review_checkout'] and not Path(result['cwd']).exists(), result
print(json.dumps(result))
sys.exit(result['exit_code'])
"#;
    pg_worker_core::executable_test_support::write_private_executable(
        folder.path().join("python3"),
        format!("#!{executable}\n{script}"),
    );
    let output = python
        .current_dir(&root)
        .env("PG_FIXTURE_PYTHON_BIN", folder.path())
        .env("PG_FIXTURE_REAL_SPAWND", spawnd)
        .env("PYTHONPATH", root.join("src"))
        .env("HOME", folder.path())
        .env("XDG_CONFIG_HOME", folder.path().join("config"))
        .env("XDG_STATE_HOME", folder.path().join("state"))
        .env("PLANGRAPH_SETTINGS", "")
        .env_remove("PLANGRAPH_BIN")
        .env_remove("PLANGRAPH_LIFECYCLE_PUBLISHER")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", r#"
from pathlib import Path
import hashlib, os, shlex, shutil, subprocess, sys, tempfile
from unittest.mock import patch
from plangraph.spawner import host_ready, overflow, seat_spawn
from plangraph.spawner.prompt_input import checkout_env
from plangraph.spawner.service import SpawnService

def git(repo, *args):
    return subprocess.check_output(['git', '-C', str(repo),
        '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
        '-c', 'commit.gpgsign=false', *args], text=True, env=checkout_env()).strip()
with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    source, target, origin = (root / name for name in ('source', 'target', 'origin'))
    git(root, 'init', '-q', '-b', 'main', str(source))
    git(source, 'commit', '--allow-empty', '-qm', 'public base')
    public = git(source, 'rev-parse', 'HEAD')
    git(source, 'update-ref', 'refs/remotes/origin/main', public)
    git(root, 'clone', '-q', '--bare', '--no-local', str(source), str(origin))
    git(root, 'clone', '-q', '--no-local', str(origin), str(target))
    git(source, 'commit', '--allow-empty', '-qm', 'earlier unpushed review')
    base = git(source, 'rev-parse', 'HEAD')
    (source / 'change.txt').write_text('reviewed exactly')
    git(source, 'add', 'change.txt')
    git(source, 'commit', '-qm', 'unpushed head')
    head = git(source, 'rev-parse', 'HEAD')
    absent = subprocess.run(['git', '-C', target, 'cat-file', '-e', head],
                            env=checkout_env(), capture_output=True)
    assert absent.returncode != 0
    folder = Path(os.environ['PG_FIXTURE_PYTHON_BIN'])
    run = subprocess.run
    transfers = []
    def transport(argv, **options):
        if argv[0] == 'ssh':
            transfers.append('ssh')
            env = dict(os.environ, PATH=str(folder) + os.pathsep + os.environ['PATH'])
            return run(['/bin/sh', '-c', argv[-1]], env=env, **options)
        if argv[0] == 'scp':
            transfers.append('scp')
            destination, = shlex.split(argv[-1].split(':', 1)[1])
            for path in argv[2:-1]:
                shutil.copy(path, destination)
            return subprocess.CompletedProcess(argv, 0)
        return run(argv, **options)

    def capabilities(name):
        return {'id': name, 'caps': {'mem_floor_mb': 3000}, 'warmup': {'ramp_mb': {'review': 512}}}

    registry = {'self': 'origin', 'hosts': [capabilities('origin'), capabilities('worker')]}
    host = {'ssh': 'fixture', 'registry': True, 'repo': str(target), 'remote_placement': True,
            'repos': {'plangraph': str(target)}, 'spawner_src': str(Path.cwd() / 'src')}
    config = {'registry': True, 'hosts': {'worker': host},
              'public_repos': [str(source)], 'public_repo_ids': {'plangraph': str(source)}}
    def readiness(host):
        return {'ok': True, 'fresh': True, 'disk_free_gb': 30, 'live_runs': 0,
                'mem_available_mb': 50000 if host == 'worker' else 10000}

    card = {'repository_review_required': True, 'diff_ref': {'repo': str(source), 'base': base, 'head': head}}
    service = SpawnService(state=root / 'origin-state')
    def admit(cwd=source):
        return service.admit_spawn({'role': 'review', 'cwd': str(cwd), 'prompt': 'fixture'}, card=dict(card))

    with (
        patch.dict(os.environ, PLANGRAPH_HOST='origin', PLANGRAPH_HOST_NAME='origin',
                   PLANGRAPH_PLACED_HOST='', PLANGRAPH_ADMISSION_WAIT_S='0'),
        patch('subprocess.run', side_effect=transport),
        patch.object(overflow, 'registry_caps', return_value=registry),
        patch.object(overflow, 'placement_config', side_effect=lambda *_: dict(config)),
        patch.object(overflow, 'read_readiness', side_effect=readiness),
        patch.object(seat_spawn, 'resources', return_value=(0, 10000)),
        patch.object(host_ready, 'local_disk_admission', return_value=(None, None)),
    ):
        host['remote_placement'] = False
        assert admit() is None
        assert not transfers
        host['remote_placement'] = True
        config['public_repos'] = []
        assert admit() is None
        assert not transfers
        config['public_repos'] = [str(source)]
        assert admit(cwd=target) is None
        assert not transfers
        card['cwd'] = str(source)
        receipt = admit()
        assert receipt and receipt['status'] == 'completed', receipt
        assert receipt['head_sha'] == head and receipt['host'] == 'worker', receipt
        assert receipt['overflow_remote'] and receipt['placement']['host'] == 'worker', receipt
    assert git(target, 'merge-base', base, head) == base
    assert git(target, 'show', head + ':change.txt') == 'reviewed exactly'
    assert git(target, 'rev-parse', 'HEAD') == public

    git(source, 'update-ref', 'refs/review/base', base)
    git(source, 'update-ref', 'refs/review/head', head)
    bundle = root / 'published-review.bundle'
    git(source, 'bundle', 'create', str(bundle), 'refs/review/base', 'refs/review/head', '^' + public)
    bundle_hash = hashlib.sha256(bundle.read_bytes()).hexdigest()
    prompt_hash = hashlib.sha256(b'fixture').hexdigest()
    target = root / 'bundle-worker'
    git(root, 'clone', '-q', '--no-local', str(origin), str(target))
    git(target, 'remote', 'remove', 'origin')
    git(target, 'update-ref', 'refs/remotes/origin/main', public)
    host['repo'] = host['repos']['plangraph'] = str(target)
    source.rename(root / 'offline-source')
    del card['cwd']
    card['review_bundle'] = dict(path=str(bundle), sha256=bundle_hash, prompt_sha256=prompt_hash)
    with (
        patch('subprocess.run', side_effect=transport),
        patch.dict(os.environ, PLANGRAPH_HOST='origin', PLANGRAPH_HOST_NAME='origin',
                   PLANGRAPH_PLACED_HOST='', PLANGRAPH_ADMISSION_WAIT_S='0'),
        patch.object(overflow, 'registry_caps', return_value=registry),
        patch.object(overflow, 'placement_config', side_effect=lambda *_: dict(config)),
        patch.object(overflow, 'read_readiness', side_effect=readiness),
        patch.object(seat_spawn, 'resources', return_value=(0, 10000)),
        patch.object(host_ready, 'local_disk_admission', return_value=(None, None)),
    ):
        result = service.admit_spawn({'role':'review', 'prompt':'fixture'}, card=dict(card))
        assert result and result['status'] == 'completed', result
        assert result['head_sha'] == head and not source.exists(), result
        assert result['review_input'] == dict(base=base, head=head,
            sha256=bundle_hash, prompt_sha256=prompt_hash), result
        for change in ({'sha256':'0' * 64}, {'prompt_sha256':'0' * 64}):
            broken = dict(card, review_bundle=dict(card['review_bundle'], **change))
            result = service.admit_spawn({'role':'review', 'prompt':'fixture'}, card=broken)
            assert result and result['status'] == 'refused', result
        git(target, 'update-ref', '-d', 'refs/remotes/origin/main')
        missing = service.admit_spawn({'role':'review', 'prompt':'fixture'}, card=dict(card))
        assert missing['reason'] == 'base_stale: git_failed', missing
        tree = git(target, 'rev-parse', public + '^{tree}')
        newer = git(target, 'commit-tree', tree, '-p', public, '-m', 'newer default')
        git(target, 'update-ref', 'refs/remotes/origin/main', newer)
        # D-7171: a review on a base one commit behind that merges cleanly starts and records the lag.
        lagging = service.admit_spawn({'role':'review', 'prompt':'fixture'}, card=dict(card))
        assert lagging['status'] == 'completed' and lagging.get('base_behind') == 1, lagging
    assert git(target, 'rev-parse', 'HEAD') == public
"#])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
