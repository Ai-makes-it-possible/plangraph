use super::keeper_postgres;

/// Run a keeper storage observation in the same disposable backend as the schema test.
fn observe(fixture: &str, args: &[&str]) -> Option<serde_json::Value> {
    let dir = tempfile::tempdir().unwrap();
    let output = keeper_postgres::command()?
        .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .arg(fixture)
        .arg(dir.path().join("keeper.db"))
        .args(args)
        .output()
        .unwrap();
    if output.status.code() == Some(77) {
        eprintln!("{}", String::from_utf8_lossy(&output.stderr));
        return None;
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Some(serde_json::from_slice(&output.stdout).unwrap())
}

fn upsert_locked_item(state: &str) {
    let fixture = r#"
import json, os, sys
from pathlib import Path
import psycopg
from psycopg import sql
sys.path.insert(0, str(Path.cwd() / 'tests'))
from keeper_util import World, seed, to_done

world = World(Path(sys.argv[1]).parent)
try:
    (key,) = seed(world, [('X', [])])
    if sys.argv[2] == 'done':
        to_done(world, key)
    else:
        world.store.cancel(world.p('router'), key, 'fixture')
    original = world.store._item(key)['title']
    try:
        world.conn.execute("INSERT INTO items SELECT * FROM items WHERE key=? "
                           "ON CONFLICT(key) DO UPDATE SET title='changed'", (key,))
        error = None
    except psycopg.Error as exc:
        error = [exc.sqlstate, str(exc)]
    print(json.dumps([original, world.store._item(key)['title'], error]))
finally:
    schema = world.conn.schema
    world.close()
    with psycopg.connect(os.environ['PG_DSN'], autocommit=True) as admin:
        admin.execute(sql.SQL('DROP SCHEMA {} CASCADE').format(sql.Identifier(schema)))
"#;
    let Some(value) = observe(fixture, &[state]) else {
        return;
    };
    assert_eq!(value[0], value[1]);
    assert_eq!(value[2][0], "23000");
    assert!(value[2][1].as_str().unwrap().contains("key is locked"));
}

pub(crate) fn test_insert_or_replace_done_row_aborts() {
    upsert_locked_item("done");
}

pub(crate) fn test_insert_or_replace_cancelled_row_aborts() {
    upsert_locked_item("cancelled");
}

pub(crate) fn test_open_without_create_still_refuses_a_non_keeper_file() {
    let fixture = r#"
import json, os, sys
import psycopg
from psycopg import sql
from plangraph.keeper.db import open_db
from plangraph.keeper.db_pg import derive_schema

name = derive_schema(sys.argv[1])
schema = sql.Identifier(name)
with psycopg.connect(os.environ['PG_DSN'], autocommit=True) as admin:
    admin.execute(sql.SQL('CREATE SCHEMA {}').format(schema))
    try:
        admin.execute(sql.SQL('CREATE TABLE {}.foreign_table (id BIGINT)').format(schema))
        try:
            conn = open_db(sys.argv[1], backend='postgres', schema=name)
        except RuntimeError as exc:
            print(json.dumps(str(exc)))
        else:
            conn.close()
            print('null')
    finally:
        admin.execute(sql.SQL('DROP SCHEMA {} CASCADE').format(schema))
"#;
    let Some(value) = observe(fixture, &[]) else {
        return;
    };
    assert!(value
        .as_str()
        .unwrap()
        .contains("not a keeper database (postgres schema missing)"));
}

pub(crate) fn test_lock_pg_queries_live_pg_locks_and_keeps_postboot_holder() {
    let fixture = r#"
import json, os, sys
import psycopg
from psycopg import sql
from plangraph.keeper.db_pg import derive_schema, lock_pg
from plangraph.keeper.errors import KeeperLocked

dsn = os.environ['PG_DSN']
with psycopg.connect(dsn, autocommit=True) as admin:
    # Exercise signed hashtext values without ever acquiring the shared keeper lock.
    name, key = admin.execute(
        "SELECT name, hashtext(name) FROM "
        "(SELECT %s || '_lock_' || i AS name FROM generate_series(1, 128) i) candidates "
        "WHERE hashtext(name) < 0 LIMIT 1", (derive_schema(sys.argv[1]),)).fetchone()
    try:
        first = lock_pg(sys.argv[1], dsn=dsn, schema=name)
        try:
            try:
                displaced = lock_pg(sys.argv[1], dsn=dsn, schema=name)
            except KeeperLocked as exc:
                message = str(exc)
            else:
                displaced.release()
                message = None
            held = first.alive()
        finally:
            first.release()
        second = lock_pg(sys.argv[1], dsn=dsn, schema=name)
        second.release()
        print(json.dumps([key, message, held]))
    finally:
        admin.execute(sql.SQL('DROP SCHEMA IF EXISTS {} CASCADE').format(sql.Identifier(name)))
"#;
    let Some(value) = observe(fixture, &[]) else {
        return;
    };
    assert!(value[0].as_i64().unwrap() < 0);
    assert!(value[1].as_str().unwrap().contains("postgres schema"));
    assert_eq!(value[2], true);
}

pub(crate) fn test_ddl_and_writable_schema_denied() {
    let fixture = r#"
import contextlib, json, os, sys
import psycopg
from psycopg import sql
from plangraph.keeper.db import open_db

dsn = os.environ['PG_DSN']
with contextlib.closing(open_db(sys.argv[1], create=True)) as conn:
    schema = sql.Identifier(conn.schema)
    role = sql.Identifier('_fixture_' + conn.schema)
    with psycopg.connect(dsn, autocommit=True) as admin:
        admin.execute(sql.SQL('CREATE ROLE {}').format(role))
        try:
            admin.execute(sql.SQL('GRANT USAGE ON SCHEMA {} TO {}').format(schema, role))
            admin.execute(sql.SQL('GRANT SELECT, UPDATE ON {}.items TO {}').format(schema, role))
            admin.execute(sql.SQL('SET search_path TO {}').format(schema))
            admin.execute(sql.SQL('SET ROLE {}').format(role))
            results = []
            for statement in [
                'DROP TRIGGER trg_events_append_only_update ON events',
                'ALTER TABLE items ADD COLUMN unexpected TEXT',
                'CREATE TABLE unexpected (x TEXT)',
                'UPDATE items SET title=title WHERE false',
            ]:
                try:
                    admin.execute(statement)
                    results.append(None)
                except psycopg.Error as error:
                    results.append(error.sqlstate)
            print(json.dumps(results))
        finally:
            admin.execute('RESET ROLE')
            admin.execute(sql.SQL('DROP OWNED BY {}').format(role))
            admin.execute(sql.SQL('DROP ROLE {}').format(role))
            admin.execute(sql.SQL('DROP SCHEMA {} CASCADE').format(schema))
"#;
    let Some(value) = observe(fixture, &[]) else {
        return;
    };
    assert_eq!(value, serde_json::json!(["42501", "42501", "42501", null]));
}
