use std::{fs, process::Command};

#[path = "../../test_support/python.rs"]
mod test_python;

/// A missing role refuses both routed and explicit requests after only the registry read.
#[cfg(unix)]
#[test]
fn none_role_refuses_after_only_the_genconfig_read() {
    use pg_worker_core::executable_test_support::write_private_executable;
    use std::env;

    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let fake = bin.join("pg-spawnd");
    write_private_executable(
        &fake,
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$PG_GENCONFIG_LOG"
test "$#" = 2 && test "$1" = genconfig && test "$2" = generate || exit 22
printf '%s\n' '{"overflow-hosts.json":{"hosts":{},"public_repos":[]}}'
"#,
    );
    let log = root.path().join("genconfig.log");
    let mut python = test_python::command();
    let search = python
        .get_envs()
        .find_map(|(key, value)| (key == "PATH").then_some(value).flatten())
        .unwrap();
    let path = env::join_paths([bin].into_iter().chain(env::split_paths(search))).unwrap();
    let output = python
        .current_dir(root.path())
        .env("PATH", path)
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path())
        .env("PLANGRAPH_SETTINGS", "")
        .env("PG_GENCONFIG_LOG", &log)
        .env_remove("PLANGRAPH_LIFECYCLE_PUBLISHER")
        .args(["-c", r#"
import asyncio
import json
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace
from unittest.mock import patch

from plangraph.spawner import cli, host_ready, launch_spec, seat_spawn
from plangraph.spawner.service import SpawnService

root, fake = map(Path, sys.argv[1:])
config = root / 'plangraph'
config.mkdir()
(config / 'hosts.json').write_text('{"self":"local","hosts":[]}')

def no_launch(*args, **kwargs):
    raise AssertionError('seat launch forbidden')

spawn_process = subprocess.Popen
def only_projection(argv, *args, **kwargs):
    assert list(argv) == [str(fake), 'genconfig', 'generate'], argv
    return spawn_process(argv, *args, **kwargs)

async def same_thread(call, *args, **kwargs):
    return call(*args, **kwargs)

with (patch.object(asyncio, 'to_thread', same_thread),
      patch.object(subprocess, 'Popen', only_projection),
      patch.object(cli, '_start_supervisor', no_launch),
      patch.object(seat_spawn, 'resources', return_value=(0, 64000)),
      patch.object(host_ready, 'local_disk_admission', return_value=(None, None))):
    for explicit in (False, True):
        state = root / str(explicit)
        service = SpawnService(SimpleNamespace(jobs={}, spawn=no_launch), state)
        options = {'leg': 'mimo-v2.6-flash'} if explicit else {}
        try:
            asyncio.run(service.spawn(card={'estimate_tokens': 1}, prompt='\x0b', role=None, **options))
        except ValueError as error:
            assert str(error).startswith('role must be implement'), error
        else:
            raise AssertionError(f'role=None accepted with explicit={explicit}')
        record_path, = (state / 'runs').glob('*/record.json')
        record = json.loads(record_path.read_text())
        assert record['role'] is None and record['status'] == 'failed', record

    req = dict(run_id='run-' + 'c' * 32, job_id='test', role=None, dry_run=False,
               leg='mimo-v2.6-flash', prompt='\x0b', card={},
               cwd=str(root), state=str(root / 'spec-state'))
    try:
        launch_spec.build(req)
    except launch_spec.InvalidRequest as error:
        assert str(error) == 'role', error
    else:
        raise AssertionError('launch spec accepted role=None')
    assert not (root / 'spec-state').exists()
"#])
        .arg(root.path())
        .arg(fake)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(log).unwrap(),
        "genconfig generate\ngenconfig generate\n"
    );
}

/// Check and publish projections through the native command with no Python on PATH.
#[test]
fn genconfig_command_checks_and_writes_registry_projections() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("plangraph");
    fs::create_dir(&config).unwrap();
    let registry = config.join("hosts.json");
    fs::write(
        &registry,
        r#"{"hosts":[{"id":"local","transport":"local"},{"id":"a.b","transport":"ssh","os":"linux","repos":{"plangraph":{"root":"/srv/fixture"}}}]}"#,
    )
    .unwrap();

    let run = |operation| {
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env_clear()
            .env("XDG_CONFIG_HOME", root.path())
            .env("PATH", root.path())
            .args(["genconfig", operation])
            .output()
            .unwrap()
    };
    let rejected = run("check");
    assert_eq!(rejected.status.code(), Some(1));
    let diagnostic = String::from_utf8_lossy(&rejected.stderr);
    assert_eq!(diagnostic.lines().count(), 1);
    assert!(diagnostic.contains(r#"hosts[1].id: "a.b""#), "{diagnostic}");
    assert!(!config.join("ps-hosts.json").exists());

    fs::write(&registry, r#"{"hosts":[]}"#).unwrap();
    let drift = run("check");
    assert_eq!(drift.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&drift.stdout).contains("2 files differ"));
    assert!(!config.join("overflow-hosts.json").exists());
    assert!(run("write").status.success());
    let current = run("check");
    assert!(current.status.success(), "{current:?}");
    assert!(String::from_utf8_lossy(&current.stdout).contains("0 files differ"));
}

/// Keep projection diagnostics at the calling boundary and preserve configured paths on failure.
#[test]
fn genconfig_python_bridges_preserve_failures_and_remote_fallbacks() {
    let root = tempfile::tempdir().unwrap();
    let output = test_python::command()
        .args([
            "-c",
            r#"
import json
import os
import subprocess
import sys
from pathlib import Path
from unittest.mock import patch
from plangraph.fleet_sync import genconfig
from plangraph import fleet_snapshot
from plangraph.spawner.remote_ps import registry_sources, _registry_entry

root, cli = Path(sys.argv[1]), sys.argv[2]
first = dict(id='worker', aliases=['build', 'BUILD', 'shared'], ssh_target='shared-target',
             os='linux', transport='ssh', repos={'plangraph': {'root': '/srv/worker'}},
             caps={'mem_floor_mb': 4096})
second = dict(id='guest', aliases=['shared'], ssh_target='shared-target',
              os='linux', transport='ssh', repos={'plangraph': {'root': '/srv/guest'}},
              wsl_distro='Fixture', caps={'mem_floor_mb': 4096})
(root / 'hosts.json').write_text(json.dumps({'hosts': [first, second]}))

with (patch.object(fleet_snapshot, '_projection_binary', return_value=cli),
      patch.dict(os.environ, PLANGRAPH_LIFECYCLE_PUBLISHER=cli)):
    rejected = subprocess.run([cli, 'genconfig', 'generate'], input='{"hosts": false}',
                              encoding='utf-8', capture_output=True, timeout=30)
    assert rejected.returncode == 1, rejected
    assert 'invalid registry field hosts' in rejected.stderr, rejected.stderr
    assert rejected.stdout == '', rejected.stdout
    try:
        genconfig.generate({'hosts': False})
    except ValueError:
        pass
    else:
        raise AssertionError('failed projection was accepted by the caller')
    names, targets = registry_sources(root)
    assert names['shared'] is None
    assert names['build']['src'] == '/srv/worker/src'
    assert len(targets['shared-target']) == 2
    assert _registry_entry({'target': 'shared-target', 'wsl_distro': 'Fixture'},
                           (names, targets))['src'] == '/srv/guest/src'
    with patch.object(subprocess, 'run', side_effect=AssertionError('called doctor runner')):
        assert registry_sources(root) == (names, targets)
    (root / 'hosts.json').write_text('{')
    assert registry_sources(root) == ({}, {})
    (root / 'hosts.json').unlink()
    assert registry_sources(root) == ({}, {})
with patch.dict(os.environ, PLANGRAPH_LIFECYCLE_PUBLISHER=str(root / 'missing-helper')):
    assert registry_sources(root) == ({}, {})
"#,
        ])
        .arg(root.path())
        .arg(env!("CARGO_BIN_EXE_plangraph"))
        .output()
        .unwrap();
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{diagnostic}");
    assert!(
        diagnostic.contains("invalid registry field hosts"),
        "{diagnostic}"
    );
}

/// Direct callers see projection errors and overflow disables remote admission.
#[test]
fn genconfig_rejection_disables_overflow() {
    let output = test_python::command()
        .args([
            "-c",
            r#"
import subprocess
import sys
from unittest.mock import patch
from plangraph import fleet_snapshot
from plangraph.fleet_sync import genconfig
from plangraph.spawner.overflow import placement_config

fallback = {'hosts': {}, 'public_repos': []}
with patch.object(fleet_snapshot, '_projection_binary', return_value=sys.argv[1]):
    assert placement_config({'hosts': False}) == fallback
for error, failing_call, attribute in (
    (RuntimeError('missing helper'), fleet_snapshot, '_projection_binary'),
    (subprocess.TimeoutExpired(['pg-spawnd'], 30), subprocess, 'run'),
    (subprocess.CalledProcessError(1, ['pg-spawnd'], output='{"overflow-hosts.json":{}}'),
     subprocess, 'run'),
):
    with patch.object(fleet_snapshot, '_projection_binary', return_value=sys.argv[1]), \
         patch.object(failing_call, attribute, side_effect=error):
        try:
            genconfig.generate({'hosts': []})
        except ValueError as failure:
            assert str(error) in str(failure), failure
        else:
            raise AssertionError(f'generate did not raise for {type(error).__name__}')
        assert placement_config({'hosts': []}, 'check') == fallback
"#,
        ])
        .arg(env!("CARGO_BIN_EXE_plangraph"))
        .output()
        .unwrap();
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{diagnostic}");
    assert!(
        diagnostic.contains("invalid registry field hosts"),
        "{diagnostic}"
    );
}
