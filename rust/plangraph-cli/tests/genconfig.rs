use std::{fs, process::Command};

#[path = "../../test_support/python.rs"]
mod test_python;

/// The wrapper resolves a service's off-PATH helper and rejects malformed replies.
#[cfg(unix)]
#[test]
fn remote_sources_wrapper_preserves_discovery_and_rejects_wrong_shapes() {
    use pg_worker_core::executable_test_support::write_private_executable;
    use serde_json::{json, Value};

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let path = root.join("path");
    let installed = root.join(".local/bin");
    let release = root.join("rust/target/release");
    for dir in [&path, &installed, &release] {
        fs::create_dir_all(dir).unwrap();
    }
    let registry = root.join("hosts.json");
    fs::write(&registry, "{}").unwrap();
    let publisher = root.join("publisher");
    let run = |override_: Option<&std::path::Path>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        cmd.env("PATH", &path)
            .env("HOME", root)
            .env_remove("PLANGRAPH_LIFECYCLE_PUBLISHER");
        if let Some(publisher) = override_ {
            cmd.env("PLANGRAPH_LIFECYCLE_PUBLISHER", publisher);
        }
        let result = cmd
            .args(["genconfig", "sources-or-empty", "--checkout"])
            .arg(root)
            .arg("--registry")
            .arg(&registry)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    for (script, name) in [
        (&publisher, "publisher"),
        (&path.join("pg-spawnd"), "path"),
        (&installed.join("pg-spawnd"), "installed"),
        (&release.join("pg-spawnd"), "release"),
    ] {
        write_private_executable(
            script,
            format!("#!/bin/sh\nprintf '%s\\n' '[{{\"{name}\":{{}}}},{{}}]'\n"),
        );
    }
    assert_eq!(run(Some(&publisher)), json!([{"publisher":{}}, {}]));
    for (dir, name) in [
        (&path, "path"),
        (&installed, "installed"),
        (&release, "release"),
    ] {
        assert_eq!(run(None), json!([{(name):{}}, {}]));
        fs::remove_file(dir.join("pg-spawnd")).unwrap();
    }
    assert_eq!(run(None), json!([{}, {}]));
    for invalid in [
        r#"{"names":{},"targets":{}}"#,
        r#""ab""#,
        r#"[{},[]]"#,
        r#"[{}, {"bad":["not a route"]}]"#,
    ] {
        write_private_executable(
            &publisher,
            format!("#!/bin/sh\nprintf '%s\\n' '{invalid}'\n"),
        );
        assert_eq!(run(Some(&publisher)), json!([{}, {}]));
    }
}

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
               leg={'id': 'mimo-v2.6-flash'}, prompt='\x0b', card={},
               cwd=str(root), state=str(root / 'spec-state'))
    launch_spec._validate(dict(req, role='implement'))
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
    use serde_json::{json, Value};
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
            .env("HOME", root.path())
            .env("USERPROFILE", root.path())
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

    let mut rows = json!({"self":"local","hosts":[
        {"id":"local","transport":"local","os":std::env::consts::OS,"repos":{"plangraph":{"root":root.path()}}},
        {"id":"peer","transport":"ssh","os":"linux","repos":{"plangraph":{"root":"/srv/fixture"}},
         "caps":{"mem_floor_mb":1024,"max_load_per_core":0,"min_free_gb":10}}
    ]});
    fs::write(&registry, rows.to_string()).unwrap();
    for operation in ["check", "write"] {
        let invalid = run(operation);
        assert_eq!(invalid.status.code(), Some(1), "{invalid:?}");
        assert!(
            String::from_utf8_lossy(&invalid.stderr).contains("invalid placement caps in registry"),
            "{invalid:?}"
        );
    }
    assert!(!config.join("overflow-hosts.json").exists());
    let profiles = root.path().join("configuration/hosts");
    fs::create_dir_all(&profiles).unwrap();
    fs::write(
        profiles.join("peer.toml"),
        "host='peer'\n[limits]\nmin_free_gb=60\n",
    )
    .unwrap();
    rows["hosts"][1]["caps"]["max_load_per_core"] = json!(0.8);
    fs::write(&registry, rows.to_string()).unwrap();
    let drift = run("check");
    assert_eq!(drift.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&drift.stdout).contains("2 files differ"),
        "{drift:?}"
    );
    assert!(!config.join("overflow-hosts.json").exists());
    assert!(run("write").status.success());
    let overflow: Value =
        serde_json::from_slice(&fs::read(config.join("overflow-hosts.json")).unwrap()).unwrap();
    assert_eq!(overflow["hosts"]["peer"]["min_free_gb"], 60);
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
os.environ['PATH'] = os.pathsep.join([str(Path(cli).parent), *os.get_exec_path()])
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
    with patch.object(subprocess, 'Popen', wraps=subprocess.Popen) as popen:
        assert registry_sources(root) == (names, targets)
        popen.assert_called_once()
        argv = popen.call_args.args[0]
        assert Path(argv[0]).samefile(cli), argv
        assert argv[1:4] == ['genconfig', 'sources-or-empty', '--checkout'], argv
        assert argv[-2:] == ['--registry', root.resolve() / 'hosts.json'], argv
    if os.name == 'posix':
        installed = root / '.local/bin'
        installed.mkdir(parents=True)
        for name in ('plangraph', 'pg-spawnd'):
            (installed / name).symlink_to(Path(cli).resolve())
        with patch.dict(os.environ, HOME=str(root), USERPROFILE=str(root), PATH=str(root / 'empty-path')):
            os.environ.pop('PLANGRAPH_LIFECYCLE_PUBLISHER')
            assert registry_sources(root) == (names, targets)
    (root / 'hosts.json').write_text('{')
    assert registry_sources(root) == ({}, {})
    (root / 'hosts.json').unlink()
    with patch.object(subprocess, 'Popen', side_effect=AssertionError('no registry to project')):
        assert registry_sources(root) == ({}, {})
(root / 'hosts.json').write_text(json.dumps({'hosts': [first, second]}))
with patch.dict(os.environ, PLANGRAPH_LIFECYCLE_PUBLISHER=str(root / 'missing-helper')):
    assert registry_sources(root) == ({}, {})
with patch('shutil.which', return_value=None):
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
