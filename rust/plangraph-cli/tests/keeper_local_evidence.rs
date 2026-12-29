#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
#[path = "../../test_support/python.rs"]
mod test_python;

use pg_worker_core::{git_test_support, hash::hash_bytes};
use serde_json::{json, Value};
use std::{fs, io::Write, path::Path, process::Stdio};

const HOST: &str = "fixture-host";
const ITEM: &str = "demo:H-1";

/// Only a review citation reaches the real Rust vote command through the Python adapter.
#[test]
fn batch_review_citations_preserve_the_witness_policy() {
    use pg_worker_core::run::{chain_record, record_io::atomic_write_private};

    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs");
    let head = "a".repeat(40);
    let base = "b".repeat(40);
    let seat = |run, family, model| {
        json!({"computer":HOST,"run_id":run,
        "served_family":family,"served_model":model,"from":base,"through":head,
        "verdict":"ACCEPT","high":0,"med":0,"low":0,"guarded_paths":""})
    };
    for (id, record) in [
        (
            "run-writer",
            json!({"role":"implement","run_id":"run-writer","final_head":head,"host":HOST}),
        ),
        (
            "run-cli",
            json!({"role":"review","run_id":"run-cli","native_writer_run":"run-writer",
            "head_sha":head,"item_keys":[ITEM],"host":HOST,"status":"completed","exit_code":0,
            "verdict":"pass","test_gaming":false,"witness_kind":"cli_reported",
            "served_model":"gemini-3.1-pro","served_family":"google",
            "completion":{"head_sha":head,"finish_reason":"stop"},
            "attempts":[{"status":"completed","served_model":"gemini-3.1-pro","witness_kind":"cli_reported"}],
            "stdout_tail":"FILES READ: fixture.rs:1\nVERDICT: ACCEPT\nTEST-GAMING: no"}),
        ),
        (
            "run-unaccepted",
            json!({"role":"review","run_id":"run-unaccepted","native_writer_run":"run-writer",
            "head_sha":head,"item_keys":[ITEM],"host":HOST}),
        ),
        (
            "run-no-roster",
            json!({"role":"review","run_id":"run-no-roster","native_writer_run":"run-writer",
            "head_sha":head,"item_key":ITEM,"host":HOST,"status":"completed","exit_code":0,
            "served_model":"claude-sonnet-5-6","finish_reason":"stop","attempts":[{}],
            "completion":{"head_sha":head},
            "stdout_tail":"FILES READ: fixture.rs:1\nVERDICT: ACCEPT\nTEST-GAMING: no"}),
        ),
        (
            "run-writer-family-high",
            json!({"role":"review","run_id":"run-writer-family-high","head_sha":head,"host":HOST,
            "status":"completed","exit_code":0,"served_family":"gpt",
            "stdout_tail":"HIGH fixture.rs:1 missing check\nVERDICT: REQUEST_CHANGES"}),
        ),
    ] {
        atomic_write_private(
            &runs.join(id).join("record.json"),
            record.to_string().as_bytes(),
        )
        .unwrap();
    }
    let receipt: chain_record::Receipt<chain_record::Vote> = serde_json::from_value(json!({
        "schema":1,"batch_id":"run-writer","writer_run_id":"run-writer","repository":"demo/repo",
        "items":[{"key":ITEM,"revision":"r1"}],"time":"2026-12-26T12:00:00Z",
        "attempt":1,"state":"accepted","head":head,"basis":{"head":head,"base":base},
        "writer_families":["openai"],"waiting":[],"seats":[
            seat("run-witnessed", "anthropic", "claude-sonnet-5-6"),
            seat("run-cli", "google", "gemini-3.1-pro")],
        "witnesses":{"run-witnessed":"witnessed","run-cli":"cli_reported"}
    }))
    .unwrap();
    chain_record::write(root.path(), &receipt).unwrap();
    let installed = root.path().join(".local/bin/plangraph");
    fs::create_dir_all(installed.parent().unwrap()).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        &installed,
        fs::read(test_python::cargo_binary("plangraph").unwrap()).unwrap(),
    );
    let output = test_python::command()
        .env_remove("PG_KEEPER_POLICY_BIN")
        .env("HOME", root.path())
        .env("USERPROFILE", root.path())
        .env("PATH", "")
        .args(["-c", r#"
import json, sys
from plangraph.keeper.evidence_spawner import SpawnerRecordAdapter
runs, key, head, host = sys.argv[1:]
adapter = SpawnerRecordAdapter(None, local_runs=runs, local_host=host)
def read(run_id, cli, exact=False):
    return adapter.review_seats({'key': key, 'run_ids': json.dumps([run_id])}, head, '',
                                allow_empty=True, allow_cli_reported=cli, require_diff_head=True,
                                require_explicit_accept=exact)
assert read('run-writer', False) == []
assert read('run-writer', True, exact=True) == []
assert [(s['run_id'], s['witness_kind']) for s in read('run-cli', True, exact=True)] == [('run-cli', 'cli_reported')]
for run, cli in [('run-cli', False), ('run-unaccepted', True), ('run-no-roster', True)]:
    try:
        read(run, cli, exact=True)
    except ValueError as error:
        assert 'accepted chain vote' in str(error), error
    else:
        raise AssertionError(f'{run}: raw seat counted or refusal swallowed')
"#, runs.to_str().unwrap(), ITEM, &head, HOST]).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A mirror-only citation needs an accepted vote when the raw review belongs to a chain batch.
#[test]
fn mirror_only_batch_review_needs_the_writer_vote() {
    let root = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    for (run, batch) in [("run-batch", true), ("run-legacy", false)] {
        let mut row = json!({
            "run_id":run,"host":HOST,"role":"review","item_key":ITEM,"head_sha":head,
            "native_writer_run":"run-writer",
            "status":"completed","exit_code":0,"served_model":"claude-sonnet-5-6",
            "finish_reason":"stop","attempts":[{}],"completion":{"head_sha":head},
            "stdout_tail":"FILES READ: fixture.rs:1\nVERDICT: ACCEPT\nTEST-GAMING: no"
        });
        if batch {
            row["item_keys"] = json!([ITEM]);
        }
        let path = root.path().join(HOST).join(run);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("record.json"), row.to_string()).unwrap();
    }
    let output = test_python::command()
        .env(
            "PG_KEEPER_POLICY_BIN",
            test_python::cargo_binary("plangraph").unwrap(),
        )
        .args([
            "-c",
            r#"
import json, sys
from plangraph.keeper.evidence_spawner import SpawnerRecordAdapter
mirror, key, head = sys.argv[1:]
adapter = SpawnerRecordAdapter(mirror)
def read(run):
    return adapter.review_seats({'key': key, 'run_ids': json.dumps([run])}, head, '',
                                require_diff_head=True, require_explicit_accept=True)
assert [seat['run_id'] for seat in read('run-legacy')] == ['run-legacy']
try:
    read('run-batch')
except ValueError as error:
    assert 'accepted chain vote' in str(error), error
else:
    raise AssertionError('raw batch seat counted without the writer vote')
"#,
            root.path().to_str().unwrap(),
            ITEM,
            &head,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn clean_machine_paths_capture_the_check_result() {
    let readme = include_str!("../../../README.md");
    let workflow = include_str!("../../../.github/workflows/tests.yml");
    let clean_job = workflow
        .split_once("  readme-clean:")
        .unwrap()
        .1
        .split_once("\n  pytest:")
        .unwrap()
        .0;
    assert!(clean_job.contains("[safe]") && clean_job.contains("directory = /src/.git"));
    assert!(
        clean_job.contains("GIT_CONFIG_GLOBAL=\"$CLONE_CONFIG\" git clone --no-local /src /work")
    );
    assert!(clean_job.contains(".github/actions/fleet-helper"));
    assert!(clean_job.contains("/fleet-tools:ro"));
    let init = readme.find("git init --quiet .keeper-demo/repo").unwrap();
    let check = readme.find("pg-spawnd check --repo").unwrap();
    let publish = readme.find("$CHECK_RECORD/record.json").unwrap();
    let attach = readme.find("evidence demo:LOCAL-1").unwrap();
    assert!(init < check && check < publish && publish < attach);
    assert!(readme[attach..].contains(
        "--kind local --commit \"$CHECK_HEAD\" --host \"$CHECK_HOST\" --run \"$CHECK_RUN\""
    ));
    assert!(clean_job.contains("pg-spawnd check --repo"));
    assert!(clean_job.contains("--host \"$CHECK_HOST\" --run \"$CHECK_RUN\""));
    assert!(!readme[attach..].contains("--exit-code"));
}

/// Run Git commands against the temporary fixture repository.
fn git(root: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(root).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Write the same identity and result fields produced by a completed check card.
fn record(mirror: &Path, run: &str, commit: &str, item: &str, code: i32) {
    let run_dir = mirror.join(HOST).join(run);
    fs::create_dir_all(&run_dir).unwrap();
    fs::write(
        run_dir.join("record.json"),
        json!({
            "role": "check", "run_kind": "check", "run_id": run, "host": HOST,
            "item_key": item, "head_sha": commit, "exit_code": code, "status": "completed",
            "check_preflight": "ok", "check_output_hash": hash_bytes(b"check output"),
            "checks": [{"rc": code, "label": "check-1"}]
        })
        .to_string(),
    )
    .unwrap();
}

/// Construct Git, mirror and evidence inputs without using a real Keeper or spawner account.
fn fixture(root: &Path) -> Value {
    let repo = root.join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-qb", "main"]);
    git(&repo, &["commit", "--allow-empty", "-qm", "checked"]);
    let commit = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["commit", "--allow-empty", "-qm", "unchecked"]);
    let unchecked = git(&repo, &["rev-parse", "HEAD"]);
    let mirror = root.join("mirror");
    record(&mirror, "run-good", &commit, ITEM, 0);
    record(&mirror, "run-wrong-item", &commit, "demo:OTHER", 0);
    record(&mirror, "run-failed", &commit, ITEM, 1);
    json!({
        "config": {"repos": {"demo": {"path": repo, "ref": "main"}}, "spawner_records_dir": mirror},
        "item": {"key": ITEM, "project": "demo"},
        "ref": {"commit": commit, "host": HOST, "run_id": "run-good"},
        "bad": [
            {"commit": commit, "command": "pytest -q", "exit_code": 0},
            {"commit": "short", "host": HOST, "run_id": "run-good"},
            {"commit": unchecked, "host": HOST, "run_id": "run-good"},
            {"commit": commit, "host": HOST, "run_id": "run-missing"},
            {"commit": commit, "host": HOST, "run_id": "run-wrong-item"},
            {"commit": commit, "host": HOST, "run_id": "run-failed"}
        ]
    })
}

/// Check the regular evidence verifier and CLI ref builder through their Python transport.
#[test]
fn local_evidence_rejects_claimed_results_and_binds_the_check_record() {
    let tmp = tempfile::tempdir().unwrap();
    let input = fixture(tmp.path());
    let mut command = test_python::command();
    assert!(test_python::use_cargo_binary(&mut command, "plangraph"));
    let mut child = command
        .args(["-c", VERIFY])
        .current_dir(tmp.path())
        .env("PATH", "")
        .env("HOME", tmp.path())
        .env("USERPROFILE", tmp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(child.stdin.take().unwrap(), "{input}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        result["bad"],
        json!([false, false, false, false, false, false])
    );
    assert_eq!(result["good"], true);
    assert_eq!(result["cli_ref"], input["ref"]);
}

const VERIFY: &str = r#"
import json, sys
from plangraph.keeper import evidence
from plangraph.keeper.cli import build_parser
from plangraph.keeper.cli_local import evidence_ref

case = json.load(sys.stdin)
ctx = evidence.default_context(case['config'])
want = case['ref']
args = build_parser().parse_args(['evidence', case['item']['key'], '--kind', 'local',
                                  '--commit', want['commit'], '--host', want['host'], '--run', want['run_id']])
print(json.dumps(dict(good=evidence.verify('local', case['item'], want, ctx).ok,
    bad=[evidence.verify('local', case['item'], ref, ctx).ok for ref in case['bad']],
    cli_ref=evidence_ref(args))))
"#;

/// Attach the trusted reference through the store and close the claimed item by review.
#[test]
fn local_check_proof_satisfies_the_keeper_review_gate() {
    let tmp = tempfile::tempdir().unwrap();
    let case = tmp.path().join("case.json");
    fs::write(&case, fixture(tmp.path()).to_string()).unwrap();
    let Some(mut command) = keeper_postgres::command() else {
        return;
    };
    let output = command
        .arg(STORE)
        .arg(&case)
        .env(
            "PG_KEEPER_POLICY_BIN",
            test_python::cargo_binary("plangraph").unwrap(),
        )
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
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result, json!({"verified": true, "state": "done"}));
}

const STORE: &str = r#"
import json, sys
from pathlib import Path
from plangraph.keeper import auth, db, evidence
from plangraph.keeper.store import Store

path = Path(sys.argv[1])
case = json.loads(path.read_text())
conn = db.open_db(path.with_suffix('.db'), create=True)
try:
    router = auth.authenticate(conn, auth.add_principal(conn, 'router', 'router', [], family='human'))
    worker = auth.authenticate(conn, auth.add_principal(conn, 'w1', 'worker', ['demo'], family='codex'))
    reviewer = auth.authenticate(conn, auth.add_principal(conn, 'r1', 'reviewer', ['demo'], family='gemini'))
    store = Store(conn, ctx=evidence.default_context(case['config']))
    common = dict(project='demo', evidence_kinds=['local'], review_tier='standard')
    store.create_items(router, [
        dict(common, id='H-1', title='Local item', description='Why: local check.\nHow: run tests.',
             done_criteria='Tests pass locally.', note='no deploy needed: test fixture'),
        dict(common, id='GOAL', kind='goal', title='Demo goal', description='Why: close demo graph.\nHow: depend on H-1.',
             done_criteria='Demo done.', depends_on=['demo:H-1']),
    ])
    key = case['item']['key']
    epoch = store.claim(worker, key)['epoch']
    proof = store.add_evidence(worker, key, epoch, 'local', case['ref'])
    store.submit(worker, key, epoch)
    verdict = store.verdict(reviewer, key, True, 'local proof verified')
    print(json.dumps(dict(verified=proof['verified'], state=verdict['state'])))
finally:
    conn.close()
"#;
