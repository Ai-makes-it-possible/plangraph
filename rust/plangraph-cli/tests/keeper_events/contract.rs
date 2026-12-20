use super::keeper_postgres;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

const FIXTURE: &str = r#"
import contextlib, io, json, os, sys
from pathlib import Path
import psycopg
from psycopg import sql
from psycopg.rows import dict_row
sys.path.insert(0, str(Path.cwd() / 'tests'))
from keeper_util import World, seed
from plangraph.keeper.cli import main

root = Path(sys.argv[1])
world = World(root)
schema = sql.Identifier(world.conn.schema)
try:
    (key,) = seed(world, [('CHAIN', [])], title='Café fixture')
    world.store.claim(world.p('workerA'), key)
    item = world.store.show(world.p('router'), key)
    snapshot = world.store.snapshot(world.p('router'))
    config = root / 'keeper.json'
    config.write_text(json.dumps({'backend': 'postgres', 'pg_schema': world.conn.schema}))
    config.chmod(0o600)

    def verify():
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
            code = main(['--config', str(config), 'admin', 'verify'])
        return [code, out.getvalue()]

    clean = verify()
    with psycopg.connect(os.environ['PG_DSN'], autocommit=True, row_factory=dict_row) as outside:
        outside.execute(sql.SQL('SET search_path TO {}').format(schema))
        rows = outside.execute('SELECT seq, ts, actor, role, model, key, type, payload, prev_hash, hash '
                               'FROM events ORDER BY seq').fetchall()
        for row in rows:
            row['payload'] = json.loads(row['payload'])
        outside.execute('ALTER TABLE events DISABLE TRIGGER trg_events_append_only_update')
        outside.execute('UPDATE events SET payload=%s WHERE seq=%s', ('{"forged":1}', rows[-1]['seq']))
        outside.execute('ALTER TABLE events ENABLE TRIGGER trg_events_append_only_update')
    print(json.dumps([rows, snapshot['head_seq'], snapshot['head'], item['lease_until'], clean, verify()]))
finally:
    world.close()
    with psycopg.connect(os.environ['PG_DSN'], autocommit=True) as admin:
        admin.execute(sql.SQL('DROP SCHEMA {} CASCADE').format(schema))
"#;

fn collect() -> Option<Value> {
    let dir = tempfile::tempdir().unwrap();
    let output = keeper_postgres::command()?
        .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .arg(FIXTURE)
        .arg(dir.path())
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

/// Independently encode the contract's ASCII-only canonical JSON.
fn canonical(mut event: Value) -> String {
    event.sort_all_objects();
    let mut ascii = String::new();
    for character in event.to_string().chars() {
        if character.is_ascii() && character != '\u{7f}' {
            ascii.push(character);
        } else {
            for unit in character.encode_utf16(&mut [0; 2]) {
                write!(&mut ascii, "\\u{unit:04x}").unwrap();
            }
        }
    }
    ascii
}

#[test]
fn keeper_event_chain_and_attribution_verify_from_postgres_export() {
    let Some(result) = collect() else { return };
    let mut previous = String::new();
    let rows = result[0].as_array().unwrap();
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(row["seq"], index + 1);
        assert_eq!(row["prev_hash"], previous);
        let fields = ["ts", "actor", "role", "model", "key", "type", "payload"]
            .into_iter()
            .map(|key| (key.to_owned(), row.get(key).unwrap().clone()))
            .collect();
        let body = canonical(Value::Object(fields));
        previous = format!(
            "{:x}",
            Sha256::digest(format!("{previous}{body}").as_bytes())
        );
        assert_eq!(row["hash"], previous);
    }
    assert_eq!(result[1], rows.len());
    assert_eq!(result[2], previous);
    let lane: Vec<_> = rows
        .iter()
        .filter(|row| row["key"] == "demo:CHAIN")
        .collect();
    let [created, claimed] = lane.as_slice() else {
        panic!("{lane:?}")
    };
    assert_eq!(created["actor"], "router");
    assert_eq!(created["role"], "router");
    assert_eq!(created["type"], "item_created");
    assert_eq!(claimed["actor"], "workerA");
    assert_eq!(claimed["role"], "worker");
    assert_eq!(claimed["type"], "claimed");
    assert_eq!(claimed["payload"]["epoch"], 1);
    assert_eq!(claimed["payload"]["claimed_by"], "workerA");
    assert_eq!(claimed["payload"]["lease_until"], result[3]);
    assert_eq!(result[4][0], 0);
    assert!(result[4][1].as_str().unwrap().contains("integrity ok"));
    assert_eq!(result[5][0], 2);
    assert!(result[5][1].as_str().unwrap().contains("hash_mismatch"));
}

/// Check the backend-independent replay and terminal lookup of the frozen store.
#[test]
#[ignore = "needs plangraph:KEEPER-EVENT-FOLD-AND-TERMINAL-LOCK-IN-RUST or the owner's Python exception"]
fn false_close_reverted_legacy_store_contract() {
    use pyo3::prelude::*;
    use pyo3::types::{PyDict, PyList};
    use std::path::PathBuf;

    Python::attach(|py| -> PyResult<()> {
        let source = std::env::var_os("CLP_KEEPER_SOURCE").map_or_else(
            || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../src"),
            PathBuf::from,
        );
        py.import("sys")?.getattr("path")?.call_method1("insert", (0, source.to_str().unwrap()))?;
        let key = "demo:A";
        let json = py.import("json")?;
        let rows = json.call_method1("loads", (r#"[
            {"seq":1,"key":"demo:A","type":"item_created"},
            {"seq":2,"key":"demo:A","type":"review_passed","actor":"system","payload":{"released":true}},
            {"seq":3,"key":"demo:A","type":"false_close_reverted","actor":"router","role":"router",
             "payload":{"close_seq":2,"decision_id":"D-1","cause":"spec_only_landing","prior_state":"open"}}
        ]"#,))?;
        let unknown = PyList::empty(py);
        let events = py.import("plangraph.keeper.events")?;
        let fold = events.call_method1("fold", (&rows, &unknown))?;
        let replayed = fold.get_item(key)?.get_item("state")?.extract::<String>()?;
        let unknown = json.call_method1("dumps", (unknown,))?.extract::<String>()?;

        let conn = py.import("sqlite3")?.call_method1("connect", (":memory:",))?;
        conn.call_method1("execute", ("CREATE TABLE events (seq INTEGER, key TEXT, type TEXT, role TEXT, payload TEXT)",))?;
        let store = py.import("plangraph.keeper.store")?.getattr("Store")?.call1((&conn,))?;
        let restored = PyDict::new(py);
        restored.set_item("key", key)?;
        restored.set_item("state", "open")?;
        store.call_method1("_assert_unlocked", (&restored,))?;
        for row in rows.try_iter()? {
            let row = row?;
            conn.call_method1("execute", (
                "INSERT INTO events(seq,key,type,role,payload) VALUES(?,?,?,?,?)",
                (
                    row.get_item("seq")?,
                    row.get_item("key")?,
                    row.get_item("type")?,
                    row.call_method1("get", ("role", ""))?,
                    json.call_method1("dumps", (row.call_method1("get", ("payload",))?,))?,
                ),
            ))?;
        }
        let locked = store.call_method1("_assert_unlocked", (&restored,)).err();
        conn.call_method0("close")?;
        assert!(
            replayed == "open" && unknown == "[]" && locked.is_none(),
            "prior=open, replayed={replayed}, unknown={unknown}, guard={locked:?}"
        );
        Ok(())
    }).expect("read the existing Python Keeper checks");
}
