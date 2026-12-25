//! Review seat groups through the production service and a controlled runner.
use super::{json, test_python, Value, MUSE};
use std::{fs, path::Path};

const SPAWN_GROUP: &str = r#"
import asyncio, json, sys, time
from pathlib import Path
from unittest.mock import AsyncMock, patch
from plangraph.spawner.cli import _wait_runs, spawn_exit_code
from plangraph.spawner.runner import JobInfo, SpawnerRunner
from plangraph.spawner.service import SpawnService

case = json.loads(sys.argv[1])
state = Path(case['state'])
calls = []

class Runner(SpawnerRunner):
    async def spawn(self, *, model_or_combo, prompt, dry_run, **kwargs):
        calls.append(dict(model=model_or_combo, watchdog=kwargs['watchdog'], launched=time.time()))
        stop = case.get('stop') if len(calls) == 1 and not dry_run else None
        status = 'dry_run' if dry_run else stop or 'completed'
        job = JobInfo('fixture-' + str(len(self.jobs)), status, prompt, model_or_combo)
        job.exit_code = 124 if stop == 'timeout' else 6 if stop else 0
        if stop:
            job.events = [dict(event='watchdog_' + stop, rule='max' if stop == 'timeout' else 'stuck')]
            if case.get('dirty'):
                (Path(kwargs['cwd']) / 'review-output').write_text('untracked')
        elif not dry_run:
            if case.get('no_verdict') and (len(calls) == 1 or
                    case['no_verdict'] == 'all' and 'gemini-4' in model_or_combo):
                job.stdout = 'No review available.'
            else:
                job.stdout = 'FILES READ: src/example.rs\nVERDICT: REQUEST_CHANGES\nTEST-GAMING: no\n'
            job.response_finish_reason = 'stop'
        self.jobs[job.job_id] = job
        return job

def availability(model, **kwargs):
    admitted = ('opencode-go/muse-ember-1.1-free', 'opencode-go/subq-savant-1.4-free')
    allowed = model in admitted or case.get('alternates') and 'gemini-4' in model
    if case.get('muse_down') and 'muse-ember' in model:
        allowed = False
    return dict(state='ok' if case['dry_run'] or allowed else 'limited', evidence=None)

service = SpawnService(Runner(), state=state, leg_reader=availability)
service.client_probe = lambda _: True

async def fixture_io(function, *args, **kwargs):
    return function(*args, **kwargs)

async def spawn():
    wait = 0 if case.get('detached') else None
    group = await service._spawn(card=dict(case['card'], estimate_tokens=1000, has_tests=True),
                                 prompt='review fixture', role='review', writer_families=case['writers'],
                                 dry_run=case['dry_run'], seats=True, wait_seconds=wait, cwd=str(state))
    initial = json.loads(json.dumps(group))
    initial_status = [seat['status'] for seat in initial['seats']]
    if wait == 0:
        for row in initial['seats']:
            if task := service.tasks.get(row['run_id']):
                await task
        _wait_runs(service, initial, 2)
    if group.get('replaced_run'):
        group['original'] = service.result(group['replaced_run'])
    return dict(group=group, handshake=initial, calls=calls, initial_status=initial_status,
                exit_code=None if case['dry_run'] else spawn_exit_code(initial))

with (patch('asyncio.to_thread', fixture_io),
      patch.object(SpawnService, '_leg_prompt', return_value='review fixture'),
      patch('plangraph.routing_support.resolver.get_catalog_models', return_value=[]),
      patch('plangraph.spawner.service.admit_base', AsyncMock(return_value=True))):
    print(json.dumps(asyncio.run(asyncio.wait_for(spawn(), 10))))
"#;

/// Run the production seat-group planner with a controlled reviewer process boundary.
fn spawn_group(writers: &[&str], card: Value, dry_run: bool, mut case: Value) -> Value {
    let state = tempfile::tempdir().unwrap();
    case["state"] = json!(state.path());
    case["writers"] = json!(writers);
    case["card"] = card;
    case["dry_run"] = json!(dry_run);
    let policy = test_python::cargo_binary("plangraph").expect("build the routing policy CLI");
    let output = test_python::command()
        .env("PLANGRAPH_BIN", policy)
        .current_dir(state.path())
        .env("HOME", state.path())
        .env("XDG_CONFIG_HOME", state.path())
        .env("XDG_STATE_HOME", state.path())
        .env("PLANGRAPH_OMNIROUTE_LEG_STATE", "0")
        .env_remove("PLANGRAPH_ROUTE_POLICY")
        .env_remove("PLANGRAPH_SPAWN_ITEM")
        .env_remove("PLANGRAPH_GATEWAY_LOG_TOKEN")
        .env_remove("PLANGRAPH_GATEWAY_LOG_TOKEN_FILE")
        .env_remove("QUOTA_SNAPSHOT_DB")
        .args(["-c", SPAWN_GROUP, &case.to_string()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Verify the dry run resolves and assigns exactly the expected independent seat.
fn assert_dry_seat(group: &Value, id: &str, family: &str, effort: Value) {
    let [seat] = group["seats"].as_array().unwrap().as_slice() else {
        panic!("expected one review seat: {group}");
    };
    let leg = &seat["chosen_leg"];
    assert_eq!(seat["status"], "dry_run", "{seat}");
    assert_eq!(leg["id"], id, "{leg}");
    assert_eq!(leg["family"], family, "{leg}");
    assert_eq!(leg["harness"], "opencode", "{leg}");
    assert_eq!(leg["effort"], effort, "{leg}");
    assert_eq!(group["seat_coverage"][0]["leg"], id, "{group}");
}

/// The witness requirement prevents both the initial seat and any fallback from launching.
#[test]
fn a_witness_required_review_refuses_unwitnessed_launches() {
    let result = spawn_group(&["gpt"], json!({"witness_required":true}), true, json!({}));
    let seats = result["group"]["seats"].as_array().unwrap();
    assert!(!seats.is_empty(), "{result}");
    for seat in seats {
        assert_eq!(seat["status"], "refused", "{seat}");
        assert!(
            seat["error"]
                .as_str()
                .unwrap()
                .starts_with("witness required:"),
            "{seat}"
        );
    }
    assert_eq!(result["calls"], json!([]));
}

/// Verify the dry run assigns exactly the expected pair, each seat covering the writers.
fn assert_dry_pair(group: &Value, expected: [(&str, &str); 2]) {
    let seats = group["seats"].as_array().unwrap();
    assert_eq!(seats.len(), 2, "{group}");
    for (index, (seat, (id, family))) in seats.iter().zip(expected).enumerate() {
        assert_eq!(seat["status"], "dry_run", "{seat}");
        assert_eq!(seat["chosen_leg"]["id"], id, "{seat}");
        assert_eq!(seat["chosen_leg"]["family"], family, "{seat}");
        assert_eq!(group["seat_coverage"][index]["leg"], id, "{group}");
    }
}

/// An explicit secrets tag dispatches the two admitted families that do not train.
#[test]
fn a_credential_tag_routes_an_independent_dry_run_seat() {
    let group = spawn_group(&["gpt"], json!({"risk_tags":["secrets"]}), true, json!({}));
    assert_dry_pair(
        &group["group"],
        [
            (MUSE, "muse"),
            ("opencode-go-deepseek-v4-flash", "deepseek"),
        ],
    );
}

/// An authentication path dispatches the first admitted independent pair.
#[test]
fn an_authentication_path_routes_an_independent_dry_run_seat() {
    let group = spawn_group(
        &["deepseek"],
        json!({"paths":["src/auth/session.rs"]}),
        true,
        json!({}),
    );
    assert_dry_pair(
        &group["group"],
        [(MUSE, "muse"), ("opencode-go-subq-savant", "subq")],
    );
    assert_eq!(
        group["group"]["seats"][0]["plan"]["effort"]["risk_band"],
        "critical"
    );
}

/// Run Git with the shared isolated fixture configuration.
fn fixture_git(repo: &Path, args: &[&str]) -> String {
    let output = pg_worker_core::git_test_support::command(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Derive the credential risk band from an actual Git diff with no paths supplied.
#[test]
fn a_credential_diff_ref_is_read_during_spawn_dry_run() {
    let repo = pg_worker_core::git_test_support::main_checkout();
    for (path, message) in [
        ("ordinary.rs", "fixture ordinary path"),
        (
            "credential_store.rs",
            "fixture credential path\n\nWriter: mimo fixture",
        ),
    ] {
        fs::write(repo.path().join(path), "// Fixture\n").unwrap();
        fixture_git(repo.path(), &["add", path]);
        fixture_git(repo.path(), &["commit", "-qm", message]);
    }
    for (base, head, inferred) in [
        ("HEAD~2", "HEAD~1", json!(["gpt"])),
        ("HEAD~1", "HEAD", json!(["gpt", "mimo"])),
    ] {
        let group = spawn_group(
            &["gpt"],
            json!({"diff_ref":{"repo":repo.path(), "base":base, "head":head}}),
            true,
            json!({}),
        );
        let seat = &group["group"]["seats"][0];
        assert_eq!(seat["given_writer_families"], inferred, "{seat}");
        if head == "HEAD" {
            assert_dry_pair(
                &group["group"],
                [(MUSE, "muse"), ("opencode-go-subq-savant", "subq")],
            );
            assert_eq!(seat["plan"]["effort"]["risk_band"], "high");
        } else {
            assert_dry_seat(&group["group"], MUSE, "muse", Value::Null);
            assert_ne!(seat["plan"]["effort"]["risk_band"], "high");
        }
    }
}

/// Keep the non-workspace fallback coverage alongside the workspace matrix.
#[test]
fn a_bounded_stop_replaces_the_native_groups_single_seat() {
    let result = spawn_group(&["claude"], json!({}), false, json!({"stop": "timeout"}));
    let group = &result["group"];
    let primary = &group["original"];
    assert_eq!(primary["attempts"][0]["leg"]["id"], MUSE, "{result}");
    assert_eq!(primary["status"], "timed_out", "{result}");
    assert_replacement(group);
}

/// Run each bounded stop with both watchdog windows and both checkout outcomes.
#[test]
fn native_workspace_bounded_stops_preserve_the_head_or_refuse_dirt() {
    let repo = pg_worker_core::git_test_support::main_checkout();
    let base = fixture_git(repo.path(), &["rev-parse", "HEAD"]);
    fs::write(repo.path().join("ordinary.rs"), "// Fixture\n").unwrap();
    fixture_git(repo.path(), &["add", "ordinary.rs"]);
    fixture_git(repo.path(), &["commit", "-qm", "fixture review head"]);
    let head = fixture_git(repo.path(), &["rev-parse", "HEAD"]);
    for minutes in [5, 60] {
        for stop in ["stalled", "timeout"] {
            for dirty in [false, true] {
                let result = spawn_group(
                    &["claude"],
                    json!({"review_workspace": true, "max_min": minutes,
                           "diff_ref": {"repo": repo.path(), "base": base, "head": head}}),
                    false,
                    json!({"stop": stop, "dirty": dirty}),
                );
                let group = &result["group"];
                let calls = result["calls"].as_array().unwrap();
                let first = if dirty {
                    let seat = &group["seats"][0];
                    assert_eq!(seat["status"], "failed", "{result}");
                    assert_eq!(seat["reason"], "review_checkout_dirty", "{result}");
                    assert!(group.get("replaced_run").is_none(), "{result}");
                    assert_eq!(group["seats"].as_array().unwrap().len(), 1);
                    assert_eq!(calls.len(), 1, "{result}");
                    seat
                } else {
                    let original = &group["original"];
                    assert_eq!(original["attempts"][0]["status"], stop, "{result}");
                    assert_replacement(group);
                    assert_eq!(calls.len(), 3, "{result}");
                    for seat in group["seats"].as_array().unwrap() {
                        assert_eq!(seat["head_sha"], head, "{result}");
                    }
                    original
                };
                assert_eq!(first["attempts"][0]["leg"]["id"], MUSE, "{result}");
                assert_eq!(first["head_sha"], head, "{result}");
                let watchdog = &calls[0]["watchdog"];
                assert_eq!(watchdog["hard_max"], true, "{result}");
                assert_eq!(watchdog["max_s"], minutes * 60, "{result}");
                let started = first["started"].as_f64().unwrap();
                let expected_end = first["expected_end"].as_f64().unwrap();
                assert_eq!(expected_end, started + f64::from(minutes * 60));
                let deadline = watchdog["deadline"].as_f64().unwrap();
                if minutes == 5 {
                    assert_eq!(deadline, expected_end);
                } else {
                    assert!(deadline >= started + 1200.0 && deadline < expected_end);
                    assert!(deadline <= calls[0]["launched"].as_f64().unwrap() + 1200.0);
                }
            }
        }
    }
}

/// Verify that the same group owns the replacement and both serving families.
fn assert_replacement(group: &Value) {
    let primary = &group["original"];
    assert_eq!(group["replaced_run"], primary["run_id"], "{group}");
    assert_eq!(
        primary["seat_fallback"]["seat_group"], group["seat_group"],
        "{group}"
    );
    let seats = group["seats"].as_array().unwrap();
    assert_eq!(seats.len(), 2, "{group}");
    for (seat, id) in seats.iter().zip([MUSE, "opencode-go-subq-savant"]) {
        assert_eq!(seat["status"], "completed", "{seat}");
        assert_eq!(seat["chosen_leg"]["id"], id, "{seat}");
    }
    assert!(group["pending_replacement"].is_null(), "{group}");
}

/// Follow Muse-first and quota-degraded groups through alternate and replacement receipts.
#[test]
fn review_group_tries_admitted_alternates_before_replacing_its_seat() {
    for detached in [false, true] {
        for (muse_down, missing, chosen) in [
            (false, "", MUSE),
            (true, "", super::HYDROGEN),
            (true, "primary", "agy-gemini-4-argon-low"),
            (false, "all", MUSE),
        ] {
            let result = spawn_group(
                &["claude"],
                json!({}),
                false,
                json!({"detached": detached, "alternates": true, "muse_down": muse_down,
                       "no_verdict": missing}),
            );
            let group = &result["group"];
            let calls = result["calls"].as_array().unwrap();
            let handshake = &result["handshake"];
            if detached {
                assert_eq!(result["initial_status"], json!(["running"]), "{result}");
            }
            for key in ["seat_group", "seat_coverage", "reasons", "replaced_run"] {
                assert_eq!(handshake[key], group[key], "{result}");
            }
            assert!(handshake["pending_replacement"].is_null(), "{result}");
            assert_eq!(result["exit_code"], 0, "{result}");
            assert_eq!(group["seats"][0]["chosen_leg"]["id"], chosen, "{result}");
            if missing == "all" {
                assert_replacement(group);
                assert_eq!(calls[0]["model"], "opencode-go/muse-ember-1.1-free");
                assert_eq!(calls[1]["model"], "gemini-4-hydrogen-high");
                assert!(calls[2]["model"].as_str().unwrap().contains("argon"));
            } else {
                assert_eq!(group["seats"].as_array().unwrap().len(), 1, "{result}");
                assert_eq!(
                    calls.len(),
                    if missing.is_empty() { 1 } else { 2 },
                    "{result}"
                );
            }
        }
    }
}
