#![cfg(unix)]

#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};

#[test]
fn missing_projector_tables_return_redacted_inbox_errors() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = r#"
import json, os, sys, threading
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen
import psycopg
from psycopg import sql
from plangraph.keeper import api, auth, config, db
from plangraph.keeper.store import Store

root = Path(sys.argv[1])
path = root / 'keeper.db'
cfg = root / 'keeper.json'
cfg.write_text(json.dumps({'db': str(path), 'snapshot': str(root / 'snapshot.json')}))
cfg.chmod(0o600)
conn = db.open_db(path, create=True)
schema = sql.Identifier(conn.schema)
try:
    token = auth.add_principal(conn, 'router', 'router', [])
    server = api.make_server(Store(conn), config.load_config(cfg), host='127.0.0.1', port=0)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()

    def get(path):
        url = 'http://127.0.0.1:' + str(server.server_address[1]) + path
        request = Request(url, headers={'Authorization': 'Bearer ' + token})
        try:
            with urlopen(request, timeout=10) as response:
                return response.status, json.load(response)
        except HTTPError as error:
            with error:
                return error.code, json.load(error)

    try:
        path = '/v1/projector_watermark'
        results = [get(path)]
        with psycopg.connect(os.environ['PG_DSN'], autocommit=True) as admin:
            for table in ('projector_watermark', 'projector_alarms'):
                name, renamed = sql.Identifier(table), sql.Identifier(table + '_hidden')
                admin.execute(sql.SQL('ALTER TABLE {}.{} RENAME TO {}').format(schema, name, renamed))
                results.append(get(path))
                if table == 'projector_alarms':
                    results.append(get('/v1/alarms'))
                admin.execute(sql.SQL('ALTER TABLE {}.{} RENAME TO {}').format(schema, renamed, name))
        results.append(get(path))
        print(json.dumps(results))
    finally:
        server.shutdown()
        server.server_close()
        thread.join()
finally:
    conn.close()
    with psycopg.connect(os.environ['PG_DSN'], autocommit=True) as admin:
        admin.execute(sql.SQL('DROP SCHEMA {} CASCADE').format(schema))
"#;
    let output = keeper_postgres::command()
        .arg(fixture)
        .arg(temp.path())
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
    let results: Vec<(u16, Value)> = serde_json::from_slice(&output.stdout).unwrap();
    let healthy = (
        200,
        json!({"global": null, "workflows": [], "open_alarms": 0}),
    );
    let unavailable = (
        503,
        json!({"error": "unavailable", "msg": "projector watermark unavailable"}),
    );
    let unreadable_alarms = (
        200,
        json!({"alarms": [], "error": "alarms unreadable: UndefinedTable"}),
    );
    assert_eq!(
        results,
        [
            healthy.clone(),
            unavailable.clone(),
            unavailable,
            unreadable_alarms,
            healthy,
        ]
    );
}
