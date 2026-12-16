#![cfg(unix)]

#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
#[path = "../../test_support/python.rs"]
mod test_python;

use std::path::{Path, PathBuf};

/// Run the projection's authorization and serialized size checks without a database.
#[test]
fn keeper_placement_report_offline_contract() {
    let output = test_python::command()
        .args(["-c", CASES])
        .arg(root())
        .args(["", ""])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Run the keeper projection through the real placement helper and isolated schemas.
#[test]
fn keeper_placement_report_postgres_contract() {
    let fixture = tempfile::tempdir().unwrap();
    let schema = fixture.path().file_name().unwrap().to_str().unwrap();
    let Some(mut python) = keeper_postgres::command() else {
        return;
    };
    let output = python
        .arg(CASES)
        .arg(root())
        .arg(env!("CARGO_BIN_EXE_pg-placement-rules"))
        .arg(schema.replace('.', "").to_ascii_lowercase())
        .output()
        .unwrap();
    if output.status.code() == Some(77) {
        eprintln!("{}", String::from_utf8_lossy(&output.stderr));
        return;
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Locate the repository for the authorization gate's path comparison.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

const CASES: &str = r#"
import json
import os
import sys
from contextlib import closing, contextmanager
from pathlib import Path

root, helper, schema_id = sys.argv[1:]
sys.path.insert(0, root)
from plangraph.keeper import auth, db, placement_rules_bridge as bridge
from plangraph.keeper import placement_rules_report as projection
from plangraph.keeper.errors import Refused
from plangraph.keeper.store import Store

KEY = 'PG_RULE_HOST_WORKER_CAP_COUNT'
MEMORY = 'PG_RULE_HOST_MEMORY_FLOOR_MIB'

def edit(revision=0, value='4', scope='Fleet', **extra):
    return dict(key=KEY, value=value, scope=scope, expected_revision=revision, rollback_of=None) | extra

@contextmanager
def rejected(code=None):
    try:
        yield
    except Refused as exc:
        assert code is None or exc.code == code, exc
    else:
        raise AssertionError('expected keeper refusal')
def test_projection_is_auth_door():
    import fnmatch
    import inspect
    from tools.ci_commit_gate import AUTH_DOOR_PATHS
    root = Path(sys.argv[1])
    for entrypoint in (projection.bounded_snapshot, projection.build_report):
        path = Path(inspect.getsourcefile(entrypoint)).resolve().relative_to(root).as_posix()
        assert any(fnmatch.fnmatchcase(path, p) for p in AUTH_DOOR_PATHS)


def test_fleet_and_class_seeds_exact(keeper):
    store, principal = keeper
    report = store.placement_rules_report(principal)
    assert report['fleet']['values'] == {MEMORY: 6144, KEY: 6}
    values = [entry['values'] for entry in report['classes'].values()]
    assert sorted(values, key=lambda entry: entry[KEY]) == [
        {MEMORY: 6144, KEY: 4}, {MEMORY: 6144, KEY: 5},
    ]
    memory = next(s for s in report['specs'] if s['name'] == 'HostMemoryFloor')
    assert memory['alarm'] == 3000
    assert report['hosts'] == {}


def test_per_host_then_fleet_precedence(keeper):
    store, principal = keeper
    store.edit_placement_rule(principal, edit(value='7'))
    store.edit_placement_rule(principal, edit(1, '8', {'Host': 'fixture-primary'}))
    store.edit_placement_rule(principal, edit(2, '7000', {'Host': 'other'}, key=MEMORY))
    report = store.placement_rules_report(principal)
    assert report['fleet']['values'][KEY] == 7
    assert all(entry['values'][KEY] == 7 for entry in report['classes'].values())
    assert report['hosts']['fixture-primary']['values'][KEY] == 8
    assert report['hosts']['fixture-primary']['sources'][KEY] == 'keeper_host'
    assert report['hosts']['other']['values'][KEY] == 7
    assert report['hosts']['other']['sources'][KEY] == 'keeper_fleet'


def test_projection_labels_keeper_only_not_host_effective(keeper):
    store, principal = keeper
    classes = store.placement_rules_report(principal)['classes']
    store.edit_placement_rule(principal, edit(value='7000', scope={'Host': 'fixture-primary'}, key=MEMORY))
    report = store.placement_rules_report(principal)
    assert (report['context'], report['source'], report['revision']) == ('keeper_only', 'keeper', 1)
    assert report['hosts']['fixture-primary']['values'][KEY] == 6
    assert report['classes'] == classes
    with store._write():
        assert store._placement_rules_projection() == report


def test_invalid_stored_override_fails_closed(keeper, scope, host, key, value):
    store, principal = keeper
    store.conn.execute('INSERT INTO placement_rule_values(scope,host,key,value) VALUES(?,?,?,?)',
                       (scope, host, key, value))
    with rejected('rules_invalid'):
        store.placement_rules_report(principal)


def test_prospective_host_and_size_limits_atomic(keeper, monkeypatch):
    store, principal = keeper
    for i in range(128):
        store.edit_placement_rule(principal, edit(i, '4', {'Host': f'fixture-{i}'}))
    before = store.placement_rules(principal)
    with rejected('rules_invalid'):
        store.edit_placement_rule(principal, edit(128, '4', {'Host': 'overflow'}))
    assert store.placement_rules(principal) == before
    assert store.placement_rule_audit(principal, since=128)['events'] == []
    # Exercise the exact serialized byte boundary without generating enormous valid values.
    prospective = json.loads(json.dumps(before))
    prospective['revision'] += 1
    prospective['fleet'][KEY] = '4'
    size = len(json.dumps(prospective, separators=(',', ':')).encode())
    monkeypatch.setattr(projection, 'MAX_SNAPSHOT_BYTES', size - 1)
    with rejected('rules_invalid'):
        store.edit_placement_rule(principal, edit(128))
    assert store.placement_rules(principal) == before
    monkeypatch.setattr(projection, 'MAX_SNAPSHOT_BYTES', size)
    assert store.edit_placement_rule(principal, edit(128))['revision'] == 129


def test_non_ascii_host_envelope_boundary():
    host = 'é' * 32
    assert len(host.encode()) == 64
    snapshot = dict(revision=0, fleet={}, hosts={host: {}}, padding='')
    request = dict(op='report', snapshot=snapshot, host_class='dispatch_vm',
                   host_id=host, process={}, env_file={})

    def request_size():
        return len(json.dumps(request, separators=(',', ':')).encode()) + 1

    snapshot['padding'] = 'x' * (1024 * 1024 - request_size())
    assert request_size() == 1024 * 1024
    assert projection.bounded_snapshot(snapshot) == snapshot
    snapshot['padding'] += 'x'
    assert len(json.dumps(snapshot, separators=(',', ':')).encode()) < 1024 * 1024
    assert request_size() == 1024 * 1024 + 1
    with rejected('rules_invalid'):
        projection.bounded_snapshot(snapshot)


def test_invalid_host_ids_atomic(keeper, host):
    store, principal = keeper
    with rejected('rules_invalid'):
        store.edit_placement_rule(principal, edit(scope={'Host': host}))
    assert store.placement_rules(principal)['revision'] == 0


def test_specs_equal_rust_schema(keeper):
    store, principal = keeper
    specs = bridge.call_rules({'op': 'specs'})['specs']
    assert store.placement_rule_specs(principal) == specs
    assert store.placement_rules_report(principal)['specs'] == specs


def test_no_process_environment_disclosed(keeper, monkeypatch):
    store, principal = keeper
    secret = 'private' + '-fixture'
    binary = bridge._bin_env()['PG_PLACEMENT_RULES_BIN']
    monkeypatch.setattr(bridge, '_bin_env', lambda: {
        'PG_PLACEMENT_RULES_BIN': binary, KEY: '99', 'TOKEN': secret})
    original = projection.call_rules
    requests = []

    def call(request):
        requests.append(request)
        assert request['process'] == request['env_file'] == {}
        return original(request)

    monkeypatch.setattr(projection, 'call_rules', call)
    report = store.placement_rules_report(principal)
    assert len(requests) == 3
    assert report['fleet']['values'][KEY] == 6
    assert secret not in json.dumps(report)


def test_read_auth_and_snapshot_materialized_before_helper(keeper, monkeypatch):
    store, principal = keeper
    reader = auth.Principal('reader', 'worker', ['project'])
    assert store.placement_rule_specs(reader)
    assert store.placement_rules_report(reader)['revision'] == 0
    for denied in [auth.RunPrincipal('run:fixture', 'worker'),
                   auth.OversightPrincipal('reader', 'worker', ['project']),
                   auth.Principal('system', 'system')]:
        for method in [store.placement_rules_report, store.placement_rule_specs]:
            with rejected():
                method(denied)
    original = store._write
    active = []

    @contextmanager
    def write():
        active.append(True)
        with original():
            yield
        active.pop()

    build = projection.build_report

    def project(snapshot):
        assert not active
        store.edit_placement_rule(principal, edit())
        assert snapshot['revision'] == 0
        return build(snapshot)

    monkeypatch.setattr(store, '_write', write)
    monkeypatch.setattr('plangraph.keeper.store_placement_rules.build_report', project)
    assert store.placement_rules_report(principal)['revision'] == 0

if not schema_id:
    test_projection_is_auth_door()
    test_non_ascii_host_envelope_boundary()
else:
    import psycopg
    from psycopg import sql
    from pytest import MonkeyPatch

    def check(case, *args, patch_case=False):
        schema = f't_placement_report_{schema_id}_{check.serial}'
        check.serial += 1
        dsn = os.environ['PG_DSN']
        try:
            with MonkeyPatch.context() as patch, closing(db.open_db(
                'keeper.db', create=True, backend='postgres', dsn=dsn, schema=schema
            )) as conn:
                patch.setenv('PG_PLACEMENT_RULES_BIN', helper)
                auth.add_principal(conn, 'router', 'router', ['project'])
                auth.add_principal(conn, 'reader', 'worker', ['project'])
                assert conn.schema == schema
                keeper = (Store(conn), auth.Principal('router', 'router', ['project']))
                if patch_case:
                    case(keeper, patch)
                else:
                    case(keeper, *args)
        finally:
            with psycopg.connect(dsn, autocommit=True) as admin:
                admin.execute(sql.SQL('DROP SCHEMA IF EXISTS {} CASCADE').format(sql.Identifier(schema)))

    check.serial = 0
    for case in [
        test_fleet_and_class_seeds_exact,
        test_per_host_then_fleet_precedence,
        test_projection_labels_keeper_only_not_host_effective,
        test_specs_equal_rust_schema,
    ]:
        check(case)
    for case in [
        test_prospective_host_and_size_limits_atomic,
        test_no_process_environment_disclosed,
        test_read_auth_and_snapshot_materialized_before_helper,
    ]:
        check(case, patch_case=True)
    for scope, host, key, value in [
        ('fleet', '', KEY, 'bad'), ('host', 'fixture', KEY, 'bad'),
        ('host', 'fixture', 'UNKNOWN', '4'), ('host', '\x7f', KEY, '4'),
    ]:
        check(test_invalid_stored_override_fails_closed, scope, host, key, value)
    for host in ['', '   ', '\x00', '\x85', 'a' * 65, 'é' * 33]:
        check(test_invalid_host_ids_atomic, host)
"#;
