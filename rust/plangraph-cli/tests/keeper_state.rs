use plangraph_cli::keeper_state_artifact::{self as state, Artifact};
use std::{fs, path::Path};

#[path = "../../test_support/python.rs"]
mod test_python;

/// The package preflight rejects missing, foreign or corrupt extensions and restores the old file.
#[test]
fn keeper_state_preflight_covers_package_targets() {
    let root = tempfile::tempdir().unwrap();
    let candidate = root.path().join("candidate");
    fs::write(&candidate, b"invalid extension").unwrap();
    let artifact = Artifact::from_file(&candidate, "test-release").unwrap();
    let altered = root.path().join("altered");
    fs::write(&altered, b"altered extension").unwrap();
    assert_eq!(
        artifact.verify_file(&altered).unwrap_err().to_string(),
        "Keeper state extension digest mismatch"
    );
    let mut foreign = artifact.clone();
    foreign.abi = "foreign-abi".into();
    let refusal = "Keeper state extension platform or ABI mismatch";
    assert_eq!(
        foreign.verify_file(&candidate).unwrap_err().to_string(),
        refusal
    );
    foreign.abi.clone_from(&artifact.abi);
    foreign.platform = "foreign-platform".into();
    assert_eq!(
        foreign.verify_file(&candidate).unwrap_err().to_string(),
        refusal
    );
    assert!(artifact
        .verify_file(&candidate.with_extension("missing"))
        .is_err());
    for target in ["keeper", "worker"] {
        let checkout = root.path().join(target);
        let destination = state::package_path(&checkout);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        let mut python = test_python::command();
        assert!(state::stage_and_probe(&mut python, &checkout, &candidate, &artifact).is_err());
        assert!(!destination.exists());
        fs::write(&destination, b"previous release").unwrap();
        assert!(state::stage_and_probe(&mut python, &checkout, &candidate, &artifact).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"previous release");
    }
}

#[cfg(unix)]
#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;

/// Resolve the package relative to the test source, even with an external Cargo target.
fn checkout() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// Run the optional installed-artifact contract in a fresh interpreter.
#[test]
#[ignore = "requires a staged stable-ABI Keeper state extension"]
fn keeper_state_bindings_use_installed_extension() {
    let repo = checkout();
    let source = state::package_path(&repo);
    let artifact = Artifact::from_file(&source, "staged-test-release").unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let keeper = scratch.path().join("keeper");
    let worker = scratch.path().join("worker");
    for target in [&keeper, &worker] {
        copy_sources(&repo.join("src/plangraph"), &target.join("src/plangraph"));
    }
    let mut python = test_python::command();
    state::stage_and_probe(&mut python, &keeper, &source, &artifact).unwrap();
    let transferred = state::package_path(&keeper);
    state::stage_and_probe(
        &mut test_python::command(),
        &worker,
        &transferred,
        &artifact,
    )
    .unwrap();
    let installed = state::package_path(&worker);
    state::stage_and_probe(&mut test_python::command(), &worker, &installed, &artifact).unwrap();
    artifact.verify_file(&installed).unwrap();
    let output = test_python::command()
        .args([
            "-c",
            r#"
from plangraph.keeper import _state, events, schema, store_cards
from plangraph.keeper.store import Store
from plangraph.planner import phase_finish

assert type(_state.EVENT_TYPES) is tuple
assert type(_state.STATE_EVENT_TYPES) is frozenset
assert type(_state.INERT_EVENT_TYPES) is frozenset
assert _state.EVENT_TYPES == schema.EVENT_TYPES
assert _state.STATE_EVENT_TYPES == store_cards.STATE_EVENT_TYPES
items = [{'type': 'item_created', 'key': 'demo:A'}]
assert list(_state.fold(items).items()) == list(events.fold(items).items())

class Open:
    def execute(self, statement, parameters):
        assert 'key=?' in statement and parameters == ('demo:A',)
        return self
    def fetchone(self):
        return None

item = {'key': 'demo:A', 'state': 'open'}
assert _state.assert_unlocked(Open(), item) is None
assert Store(Open())._assert_unlocked(item) is None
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

/// Copy the package to an empty fixture without inheriting an installed extension or bytecode.
fn copy_sources(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let name = entry.file_name();
        if entry.file_type().unwrap().is_dir() && name != "__pycache__" {
            copy_sources(&path, &destination.join(name));
        } else if entry.file_type().unwrap().is_file()
            && name != "_state.abi3.so"
            && name != "_state.pyd"
        {
            fs::copy(path, destination.join(name)).unwrap();
        }
    }
}

/// Check row state, terminal events and trigger visibility on the caller's PostgreSQL transaction.
#[cfg(unix)]
#[test]
#[ignore = "requires a staged extension and an isolated PostgreSQL fixture"]
fn keeper_terminal_lock_matches_postgres() {
    let repo = checkout();
    assert!(
        state::package_path(&repo).is_file(),
        "stage the release extension first"
    );
    let mut python = keeper_postgres::command().expect("isolated PostgreSQL fixture required");
    let scratch = tempfile::tempdir().unwrap();
    let output = python
        .current_dir(repo)
        .arg(r#"
import os, sys
from pathlib import Path
import psycopg
from psycopg import sql
from plangraph.keeper import _state, events, store_cards
from plangraph.keeper.errors import ConnectionLost, Refused
sys.path.insert(0, str(Path.cwd() / 'tests'))
from keeper_util import World, seed

w = World(Path(sys.argv[1]))
db, store = w.conn, w.store
raw = db._raw
dsn = os.environ['PG_DSN']
schema = sql.Identifier(db.schema)
try:
    kinds = [('open', None), ('done', None), ('cancelled', None),
             ('done', 'review_passed'), ('done', 'closed_on_decision'),
             ('done', 'answered')]
    keys = seed(w, [(f'K{i}', []) for i in range(len(kinds))])

    def reject(statement, parameters, message):
        try:
            with raw.transaction():
                raw.execute(statement, parameters)
        except psycopg.IntegrityError as exc:
            assert exc.sqlstate == '23000' and message in str(exc)
        else:
            raise AssertionError('expected PostgreSQL trigger refusal')

    for key, (state, terminal) in zip(keys, kinds):
        db.execute('BEGIN IMMEDIATE')
        try:
            db.execute('INSERT INTO evidence (key,kind) VALUES (?,?)', (key, 'fixture'))
            db.execute('INSERT INTO edges (src,dst) VALUES (?,?)', (key, 'demo:GOAL'))
            db.execute('UPDATE items SET state=? WHERE key=?', (state, key))
            if terminal:
                events.append_event(db, 'fixture', 'router', 'router', None, key, terminal)
            item = store._item(key)
            expected = f'{key} is cancelled' if state == 'cancelled' else f'{key} is DONE' if terminal else None
            assert bool(db.execute('SELECT pgk_locked(?)', (key,)).fetchone()[0]) == bool(expected)
            for guard in (lambda: _state.assert_unlocked(db, item), lambda: store._assert_unlocked(item)):
                try:
                    guard()
                except Refused as exc:
                    assert (exc.code, exc.msg) == ('locked', expected)
                else:
                    assert expected is None
            if expected:
                safe = keys[0]
                db.execute('INSERT INTO evidence (key,kind) VALUES (?,?)', (safe, 'movable'))
                for statement, parameters in [
                    ("INSERT INTO events (seq,ts,key,type,hash) VALUES (10000,'fixture',%s,'item_defined','unused')", (key,)),
                    ("INSERT INTO evidence (key,kind) VALUES (%s,'second')", (key,)),
                    ("UPDATE evidence SET key='demo:elsewhere' WHERE key=%s", (key,)),
                    ("UPDATE evidence SET key=%s WHERE key=%s AND kind='movable'", (key, safe)),
                    ("DELETE FROM evidence WHERE key=%s", (key,)),
                    ("INSERT INTO edges (src,dst) VALUES (%s,'demo:elsewhere')", (key,)),
                    ("UPDATE edges SET src='demo:elsewhere' WHERE src=%s", (key,)),
                    ("UPDATE edges SET src=%s WHERE src='demo:GOAL' AND dst=%s", (key, key)),
                    ("DELETE FROM edges WHERE src=%s", (key,)),
                    ("INSERT INTO items (key,project,id) VALUES (%s,'demo','Duplicate')", (key,)),
                    ("UPDATE items SET key='demo:elsewhere' WHERE key=%s", (key,)),
                    ("UPDATE items SET key=%s WHERE key=%s", (key, safe)),
                    ("DELETE FROM items WHERE key=%s", (key,))
                ]:
                    reject(statement, parameters, 'key is locked')
                if terminal:
                    reject("UPDATE events SET ts='changed' WHERE key=%s", (key,), 'append-only')
                    reject("DELETE FROM events WHERE key=%s", (key,), 'append-only')
                    reject("TRUNCATE events", (), 'append-only')
                    with psycopg.connect(dsn, autocommit=True) as reader:
                        reader.execute(sql.SQL('SET search_path TO {}').format(schema))
                        assert not reader.execute('SELECT pgk_locked(%s)', (key,)).fetchone()[0]
        finally:
            db.execute('ROLLBACK')

    # Walk the production exec-owner ordering check across a subsequent state write.
    key = keys[0]
    db.execute('BEGIN IMMEDIATE')
    try:
        store_cards.STATE_EVENT_TYPES = _state.STATE_EVENT_TYPES
        events.append_event(db, 'fixture', 'worker', 'worker', None, key, 'exec_owner_changed', {'action': 'start'})
        assert not store._exec_state_after_owner(db, key)
        assert 'state_set' in _state.STATE_EVENT_TYPES
        events.append_event(db, 'fixture', 'router', 'router', None, key, 'state_set', {'state': 'waiting'})
        assert store._exec_state_after_owner(db, key)
    finally:
        db.execute('ROLLBACK')

    raw.close()
    try:
        _state.assert_unlocked(db, {'state':'cancelled','key':keys[0]})
    except Refused as exc:
        assert (exc.code, exc.msg) == ('locked', f'{keys[0]} is cancelled')
    else:
        raise AssertionError('the native guard missed cancellation')
    try:
        _state.assert_unlocked(db, {'state':'open','key':keys[0]})
    except ConnectionLost as lost:
        assert lost.phase == 'statement'
    else:
        raise AssertionError('the native guard hid a connection failure')
finally:
    w.close()
    with psycopg.connect(dsn, autocommit=True) as admin:
        admin.execute(sql.SQL('DROP SCHEMA {} CASCADE').format(schema))
"#)
        .arg(scratch.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Compare an operator-restored snapshot in sequence order without printing keeper data.
#[test]
#[ignore = "requires an authorized offline snapshot and staged Keeper state extension"]
fn keeper_fold_matches_python_snapshot_item_by_item() {
    let repo = checkout();
    let oracle: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/keeper_state/fold_golden.json")).unwrap();
    let revision = oracle["oracle_revision"].as_str().unwrap();
    let base = std::process::Command::new("git")
        .current_dir(&repo)
        .args([
            "show",
            &format!("{revision}:src/plangraph/keeper/events.py"),
        ])
        .output()
        .unwrap();
    assert!(base.status.success(), "pinned Python oracle unavailable");
    let scratch = tempfile::tempdir().unwrap();
    let pinned = scratch.path().join("events-oracle");
    fs::write(&pinned, base.stdout).unwrap();
    let mut command = test_python::command();
    pg_worker_core::test_postgres::sanitize(&mut command);
    let output = command
        .current_dir(repo)
        .args(["-c", r#"
from hashlib import sha256
import json
import os
from pathlib import Path
import sys
import types
from plangraph.keeper import _state, db_pg, events

base = types.ModuleType('plangraph.keeper._oracle')
source = Path(sys.argv[1])
exec(compile(source.read_bytes(), '<pinned oracle>', 'exec'), vars(base))
dsn = Path(os.environ['PLANGRAPH_KEEPER_STATE_SNAPSHOT_DSN_FILE']).read_text().strip()
schema = os.environ['PLANGRAPH_KEEPER_STATE_SNAPSHOT_SCHEMA']
with db_pg.read_transaction(schema, dsn) as conn:
    history = events.read_events(conn)
    assert history, 'the snapshot contains no events'
    base_unknown, native_unknown = [], []
    expected = base.fold(history, base_unknown)
    actual = _state.fold(history, native_unknown)

    def encoded(value):
        return json.dumps(value, separators=(',', ':'), ensure_ascii=True).encode('ascii')

    different_items = sum(encoded(expected.get(key)) != encoded(actual.get(key))
                          for key in expected.keys() | actual.keys())
    order_agrees = list(expected) == list(actual)
    diagnostics_agree = encoded(base_unknown) == encoded(native_unknown)
    events.read_events = base.read_events = lambda conn: history
    events.fold = lambda rows, unknown=None: _state.fold(rows, unknown)
    problems_agree = encoded(events.verify_integrity(conn)) == encoded(base.verify_integrity(conn))
    mismatch_count = different_items + sum(not agree for agree in (order_agrees, diagnostics_agree, problems_agree))
    print(json.dumps({'oracle_revision': sys.argv[2], 'history_sha256': sha256(encoded(history)).hexdigest(),
                      'first_seq': history[0]['seq'], 'last_seq': history[-1]['seq'], 'events': len(history),
                      'items': len(expected), 'mismatches': mismatch_count}))
    sys.exit(bool(mismatch_count))
"#])
        .arg(pinned)
        .arg(revision)
        .output()
        .unwrap();
    print!("{}", String::from_utf8_lossy(&output.stdout));
    assert!(
        output.status.success(),
        "offline Keeper state parity did not pass"
    );
}
