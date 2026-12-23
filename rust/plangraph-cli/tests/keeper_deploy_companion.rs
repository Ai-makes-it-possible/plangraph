//! Deploy rows count at the close gate as they do at the live gate: a oneshot needs its timer.
#[path = "../../test_support/python.rs"]
mod test_python;

/// Run `script` beside a Keeper store whose close gate asks the built CLI.
fn keeper(script: &str) {
    let root = tempfile::tempdir().unwrap();
    let prelude = r#"
import json, subprocess, sys
from plangraph.keeper import evidence as ev
from plangraph.keeper.store_close import CloseMixin

def missing(unit, rows):
    class Store(CloseMixin):
        def _frozen_release_coverage(self, item):
            return {}
        def _evidence(self, key):
            return [{'epoch': 1, 'at': 100, **row} for row in rows]
    item = {'key': 'fixture:TICK', 'description': 'Deploy-Hosts: host-a', 'epoch': 1, '_live_floor': None}
    return Store()._deploy_pending(item,
                                   [f'deploy/systemd/{unit}'], None)
"#;
    let mut command = test_python::command();
    command
        .args(["-c", &format!("{prelude}{script}")])
        .arg(root.path())
        .env("HOME", root.path())
        .env_remove("PG_LANDING_HOSTS");
    assert!(test_python::use_cargo_binary(&mut command, "plangraph"));
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn only_a_fresh_successful_oneshot_beside_its_active_timer_opens_the_gate() {
    keeper(
        r#"
import pathlib
repo, unit, host = pathlib.Path(sys.argv[1]), 'tick.service', 'host-a'
def git(*args):
    subprocess.run(['git', '-C', str(repo), '-c', 'user.name=f', '-c', 'user.email=f@example.invalid', *args],
                   check=True, capture_output=True, env={'PATH': '/usr/bin:/bin',
                   'GIT_COMMITTER_DATE': '2026-11-01T12:00:00Z', 'GIT_AUTHOR_DATE': '2026-11-01T12:00:00Z'})
git('init', '-b', 'main')
path = repo / 'deploy/systemd' / unit
path.parent.mkdir(parents=True)
path.write_text('[Service]\nType=oneshot\n')
git('add', str(path))
git('commit', '-m', 'Install tick\n\nPlan-Item: fixture:TICK')
item = {'key': 'fixture:TICK', 'project': 'fixture'}
ctx = ev.default_context({'repos': {'fixture': {'path': str(repo), 'ref': 'main'}}})
for fields, timer_host, timer_state, held in [
    ({}, host, 'active', False),
    ({'result': 'exit-code'}, host, 'active', True),
    ({'result': 'exit-code', 'is_active': 'active'}, host, 'active', True),
    ({'exec_main_exit_timestamp': '2026-11-01T12:00:00Z'}, host, 'active', True),
    ({'exec_main_exit_timestamp': 'Sun 2026-11-01 12:01:00 UTC'}, host, 'active', False),
    ({'exec_main_exit_timestamp': 'inf'}, host, 'active', True),
    ({}, 'host-b', 'active', True),
    ({}, host, 'inactive', True),
    ({}, None, None, True),
    ({'type': 'simple'}, host, 'active', True),
    ({'type': 'simple', 'is_active': 'active'}, None, None, False),
]:
    service = {'host': host, 'unit': unit, 'is_active': 'inactive', 'type': 'oneshot',
               'result': 'success', 'exec_main_exit_timestamp': '2026-11-01T12:01:00Z', **fields}
    refs = [service]
    if timer_host:
        refs.append({'host': timer_host, 'unit': 'tick.timer', 'is_active': timer_state})
    rows = [{'kind': 'deploy', 'ref': ref, 'verified': ev.verify('deploy', item, ref, ctx).ok} for ref in refs]
    assert missing(unit, rows) == ([f'{host}:{unit}'] if held else []), (fields, timer_host, timer_state)
"#,
    );
}

#[test]
fn the_live_gate_and_the_deployment_gate_share_one_companion_match() {
    keeper(
        r#"
from plangraph.keeper.evidence_types import live_evidence_status

def row(unit, active=None, **extra):
    ref = {'host': 'host-a', 'unit': unit, **extra, **({'is_active': active} if active else {})}
    return {'kind': 'deploy', 'verified': True, 'epoch': 1, 'at': 100, 'ref': ref}

item = {'epoch': 1, 'done_criteria': 'Live: the unit ran.', 'description': '', 'note': ''}
oneshot = row('job.service', type='oneshot', result='success')
timer = row('job.timer', 'active')
for rows in ([oneshot], [oneshot, timer], [oneshot, row('job.timer', 'active', host='elsewhere')]):
    assert (live_evidence_status(item, rows) is None) == (missing('job.service', rows) == [])
assert live_evidence_status(item, [oneshot, timer], since=200) == 'live_evidence_missing'
assert live_evidence_status(item, [row('daemon.service', 'active')]) is None, 'a service needs no timer'
assert live_evidence_status(item, [timer]) is None, 'a timer alone is the proof of the timer unit itself'
"#,
    );
}
