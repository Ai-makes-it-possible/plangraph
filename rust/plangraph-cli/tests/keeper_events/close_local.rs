use super::keeper_postgres;
use serde_json::Value;

#[test]
fn merged_close_with_local_witnesses_only_spawns_the_go_parser() {
    let temp = tempfile::tempdir().unwrap();
    let output = keeper_postgres::command()
        .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .arg(r#"
import contextlib, json, os, socket, subprocess, sys
from pathlib import Path
from unittest.mock import patch
import psycopg
from psycopg import sql
from pytest import MonkeyPatch
sys.path.insert(0, str(Path.cwd() / 'tests'))
from test_keeper_close_merged import HEAD, _close, unseated_w, w
from plangraph.keeper.errors import Refused

def forbidden(*args, **kwargs):
    raise AssertionError('unexpected subprocess or socket on the local merged close path')

root = Path(sys.argv[1])
parser = str(Path(sys.argv[2]).resolve())
allowed = []
popen = subprocess.Popen

def guarded(argv, *args, **kwargs):
    if len(argv) != 2 or str(Path(argv[0]).resolve()) != parser or argv[1] != 'go-statement':
        forbidden()
    allowed.append(argv[1])
    return popen(argv, *args, **kwargs)

which = __import__('shutil').which
with MonkeyPatch.context() as monkeypatch:
    with contextlib.contextmanager(unseated_w.__wrapped__)(root, monkeypatch) as world:
        w.__wrapped__(world)
        schema = sql.Identifier(world.conn.schema)
        try:
            with patch.object(subprocess, 'Popen', guarded), patch.object(socket.socket, 'connect', forbidden), \
                 patch('shutil.which', lambda name, *a, **kw: parser if name == 'plangraph' else which(name, *a, **kw)):
                closed = _close(world)['state']
                world.decision_path.write_text('| D-5505 | demo | GO #1; GO-HEAD ' + 'f' * 40 + ' |\n')
                try:
                    _close(world, key='demo:H', decision='D-5505')
                except Refused as error:
                    refused = str(error)
                else:
                    refused = ''
            print(json.dumps([closed, refused, allowed]))
        finally:
            world.conn.close()
            with psycopg.connect(os.environ['PG_DSN'], autocommit=True) as admin:
                admin.execute(sql.SQL('DROP SCHEMA {} CASCADE').format(schema))
"#)
        .arg(temp.path())
        .arg(env!("CARGO_BIN_EXE_plangraph"))
        .output().unwrap();
    if output.status.code() == Some(77) {
        eprintln!("{}", String::from_utf8_lossy(&output.stderr));
        return;
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result[0], "done");
    assert!(result[1].as_str().unwrap().contains("go_row_head_mismatch"));
    let commands = result[2].as_array().unwrap();
    assert!(!commands.is_empty());
    assert!(commands.iter().all(|command| command == "go-statement"));
}
