//! D-7461: the review route picks the seat by the writer family of the head.
#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};
use std::fs;

const SONNET: &str = "claude-sonnet-5-5-high";
const SOL: &str = "gpt-6.2-sol-medium"; // the seat id; the model runs high

const ROUTE: &str = r#"
import json, sys
from plangraph.planner.route_policy import RoutePolicy
from plangraph.planner.routing import plan_spawn

case = json.loads(sys.argv[1])
plan = plan_spawn(dict(case['card'], estimate_tokens=1000), role='review', writer_families=tuple(case['writers']),
                  policy=RoutePolicy(), installed=lambda _: True, catalog_rows=(),
                  leg_reader=lambda key, **_: dict(state='limited' if case['only'] and case['only'] not in key else 'ok', evidence=None))
first = plan.first_leg
print(json.dumps(dict(
    first=None if first is None else dict(id=first.id, model=first.model, effort=first.effort),
    seats=[dict(id=l.id, family=l.family) for l in plan.review_seats],
    legs=[dict(id=l.id, family=l.family) for l in plan.legs],
    skipped={s['leg']: s['reason'] for s in plan.skipped}, error=plan.error)))
"#;

fn python(script: &str, argument: &str) -> Value {
    let policy = test_python::cargo_binary("plangraph").expect("build the routing policy CLI");
    let output = test_python::command()
        .env("PLANGRAPH_BIN", policy)
        .env_remove("PLANGRAPH_ROUTE_POLICY")
        .args(["-c", script, argument])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// The review route when only the leg states whose key contains `only` are usable ("" keeps all).
fn route_only(writer: &str, card: Value, only: &str) -> Value {
    let case = json!({"writers":[writer], "card":card, "only":only});
    python(ROUTE, &case.to_string())
}

fn route(writer: &str, card: Value) -> Value {
    route_only(writer, card, "")
}

fn ids(rows: &Value) -> Vec<&str> {
    let rows = rows.as_array().unwrap();
    rows.iter().map(|row| row["id"].as_str().unwrap()).collect()
}

#[test]
fn a_gpt_written_head_gets_sonnet_at_high_effort_as_its_only_seat() {
    let plan = route("gpt-6.2-sol", json!({}));
    assert_eq!(
        plan["first"],
        json!({"id":SONNET, "model":"claude-sonnet-5-6", "effort":"high"}),
        "{plan}"
    );
    assert_eq!(ids(&plan["seats"]), [SONNET]);
    assert!(plan["error"].is_null(), "{plan}");
    assert!(plan["skipped"][SONNET].is_null(), "{plan}");
}

#[test]
fn a_claude_written_head_gets_gpt_at_high_effort_as_its_only_seat() {
    let plan = route("claude-sonnet-5-6", json!({}));
    assert_eq!(
        plan["first"],
        json!({"id":SOL, "model":"gpt-6.2-sol-high", "effort":"high"}),
        "{plan}"
    );
    assert_eq!(ids(&plan["seats"]), [SOL]);
    assert!(plan["error"].is_null(), "{plan}");
}

#[test]
fn a_required_pair_card_gets_two_families() {
    for writer in ["gpt-6.2-sol", "claude-sonnet-5-6"] {
        let plan = route(writer, json!({"required_review_pair":true}));
        let seats = plan["seats"].as_array().unwrap();
        assert_eq!(seats.len(), 2, "{plan}");
        assert_ne!(seats[0]["family"], seats[1]["family"]);
        assert!(plan["error"].is_null(), "{plan}");
    }
}

#[test]
fn a_high_risk_card_keeps_one_seat_outside_the_anthropic_family() {
    let plan = route("gpt-6.2-sol", json!({"risk":"high"}));
    let seats = plan["seats"].as_array().unwrap();
    assert_eq!(seats.len(), 1, "{plan}");
    assert!(
        !["claude", "gpt"].contains(&seats[0]["family"].as_str().unwrap()),
        "{plan}"
    );
    assert_eq!(plan["first"]["id"], seats[0]["id"]);
    assert!(plan["error"].is_null(), "{plan}");
}

#[test]
fn a_high_risk_card_keeps_the_claude_legs_as_later_fallbacks() {
    let plan = route("mimo", json!({"risk":"high"}));
    assert!(ids(&plan["legs"]).contains(&SONNET), "{plan}");
    assert_ne!(plan["seats"][0]["family"], "claude", "{plan}");
}

#[test]
fn a_high_risk_card_with_only_claude_usable_reports_the_missing_coverage() {
    let plan = route_only("gpt-6.2-sol", json!({"risk":"high"}), "claude");
    let error = plan["error"].as_str().unwrap_or_default();
    assert!(error.contains("seat coverage unmet"), "{plan}");
}

const SPAWN_GROUP: &str = r#"
import asyncio, json, sys
from pathlib import Path
from unittest.mock import AsyncMock, patch
from plangraph.spawner.runner import JobInfo, SpawnerRunner
from plangraph.spawner.service import SpawnService

case = json.loads(sys.argv[1])
state = Path(case['state'])

class Runner(SpawnerRunner):
    async def spawn(self, *, model_or_combo, prompt, dry_run, **kwargs):
        stopped = not dry_run and model_or_combo == 'gpt-6.2-sol-high'
        status = 'dry_run' if dry_run else 'timeout' if stopped else 'completed'
        job = JobInfo('fixture-' + str(len(self.jobs)), status, prompt, model_or_combo)
        job.exit_code = 124 if stopped else 0
        if stopped:
            job.events = [dict(event='watchdog_timeout', rule='max')]
        elif not dry_run:
            job.stdout = 'FILES READ: src/example.rs\nVERDICT: REQUEST_CHANGES\nTEST-GAMING: no\n'
            job.response_finish_reason = 'stop'
        self.jobs[job.job_id] = job
        return job

def availability(model, **kwargs):
    admitted = ('gpt-6.2-sol-high', 'gpt-6.2-sol-medium', 'cx-gpt-6.2-sol-medium',
                'omniroute/cx-gpt-6.2-sol-medium', 'opencode-go/muse-ember-1.1-free',
                'opencode-go/subq-savant-1.4-free')
    return dict(state='ok' if case['dry_run'] or model in admitted else 'limited', evidence=None)

service = SpawnService(Runner(), state=state, leg_reader=availability)
service.client_probe = lambda _: True

async def fixture_io(function, *args, **kwargs):
    return function(*args, **kwargs)

async def spawn():
    group = await service._spawn(card=dict(case['card'], estimate_tokens=1000, has_tests=True),
                                 prompt='review fixture', role='review', writer_families=case['writers'],
                                 dry_run=case['dry_run'], seats=True, wait_seconds=None, cwd=str(state))
    if group.get('replaced_run'):
        group['original'] = service.result(group['replaced_run'])
    return group

with (patch('asyncio.to_thread', fixture_io),
      patch('plangraph.routing_support.resolver.get_catalog_models', return_value=[]),
      patch('plangraph.spawner.service.admit_base', AsyncMock(return_value=True))):
    print(json.dumps(asyncio.run(asyncio.wait_for(spawn(), 10))))
"#;

/// Run the production seat-group planner with a controlled reviewer process boundary.
fn spawn_group(writers: &[&str], card: Value, dry_run: bool) -> Value {
    let state = tempfile::tempdir().unwrap();
    let case = json!({"state":state.path(), "writers":writers, "card":card, "dry_run":dry_run});
    let output = test_python::command()
        .current_dir(state.path())
        .env("HOME", state.path())
        .env("XDG_CONFIG_HOME", state.path())
        .env("XDG_STATE_HOME", state.path())
        .env("PLANGRAPH_OMNIROUTE_LEG_STATE", "0")
        .env_remove("PLANGRAPH_ROUTE_POLICY")
        .env_remove("PLANGRAPH_SPAWN_ITEM")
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
    assert_eq!(leg["effort"], effort, "{leg}");
    assert_eq!(group["seat_coverage"][0]["leg"], id, "{group}");
}

/// An explicit secrets tag uses the first admitted non-GPT seat and its default effort.
#[test]
fn a_credential_tag_routes_an_independent_dry_run_seat() {
    let group = spawn_group(&["gpt"], json!({"risk_tags":["secrets"]}), true);
    assert_dry_seat(&group, "opencode-go-muse-ember", "muse", Value::Null);
}

/// An authentication path uses the first admitted non-DeepSeek seat at high effort.
#[test]
fn an_authentication_path_routes_an_independent_dry_run_seat() {
    let group = spawn_group(
        &["deepseek"],
        json!({"paths":["src/auth/session.rs"]}),
        true,
    );
    assert_dry_seat(&group, SOL, "gpt", json!("high"));
    assert_eq!(group["seats"][0]["plan"]["effort"]["risk_band"], "critical");
}

/// Derive the credential risk band from an actual Git diff with no paths supplied.
#[test]
fn a_credential_diff_ref_is_read_during_spawn_dry_run() {
    let repo = pg_worker_core::git_test_support::main_checkout();
    fs::write(repo.path().join("credential_store.rs"), "// Fixture\n").unwrap();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    git(&["add", "credential_store.rs"]);
    git(&[
        "commit",
        "-qm",
        "fixture credential path\n\nWriter: mimo fixture",
    ]);
    let group = spawn_group(
        &["claude"],
        json!({"diff_ref":{"repo":repo.path(), "base":"HEAD~1", "head":"HEAD"}}),
        true,
    );
    assert_dry_seat(&group, SOL, "gpt", json!("high"));
    let seat = &group["seats"][0];
    assert_eq!(seat["given_writer_families"], json!(["claude", "mimo"]));
    assert_eq!(seat["plan"]["effort"]["risk_band"], "high");
}

/// A bounded stop replaces the ordinary seat with both weak seats in the same group.
#[test]
fn a_bounded_stop_replaces_the_native_groups_single_seat() {
    let group = spawn_group(&["claude"], json!({}), false);
    let primary = &group["original"];
    assert_eq!(primary["attempts"][0]["leg"]["id"], SOL, "{group}");
    assert_eq!(primary["status"], "timed_out", "{primary}");
    assert_eq!(group["replaced_run"], primary["run_id"]);
    assert_eq!(primary["seat_fallback"]["seat_group"], group["seat_group"]);
    assert_eq!(
        group["seats"]
            .as_array()
            .unwrap()
            .iter()
            .map(|seat| {
                assert_eq!(seat["status"], "completed", "{seat}");
                seat["chosen_leg"]["id"].as_str().unwrap()
            })
            .collect::<Vec<_>>(),
        ["opencode-go-muse-ember", "opencode-go-subq-savant"]
    );
    assert!(group["pending_replacement"].is_null(), "{group}");
}

/// Resolve the registered review leg with its native client missing.
#[test]
fn a_missing_codex_client_resolves_the_inline_opencode_sol_leg() {
    let leg = python(
        "import json\nfrom dataclasses import asdict\nfrom plangraph.planner.legs import REVIEW_GPT, resolve_harness, spawnable_legs\n\
         leg = next(l for l in spawnable_legs() if l.id == REVIEW_GPT)\n\
         print(json.dumps(asdict(resolve_harness(leg, lambda _: False).leg)))",
        "",
    );
    assert_eq!(
        (
            &leg["harness"],
            &leg["model"],
            &leg["harness_fallback"],
            &leg["tool_mode"]
        ),
        (
            &json!("opencode"),
            &json!("omniroute/cx-gpt-6.2-sol-high"),
            &json!("client_missing"),
            &json!("inline-only")
        )
    );
}

#[test]
fn subq_is_the_last_resort_and_kimi_is_no_review_leg() {
    let plan = route("gpt-6.2-sol", json!({}));
    let legs = ids(&plan["legs"]);
    let subq = legs
        .iter()
        .position(|id| *id == "opencode-go-subq-savant")
        .unwrap();
    assert!(
        legs[subq + 1..].iter().all(|id| id.contains("argon")),
        "{plan}"
    );
    let kimi = python(
        "import json, sys\nfrom plangraph.planner.legs import spawnable_legs\n\
         print(json.dumps([l.id for l in spawnable_legs() if 'review' in l.roles and 'kimi' in l.model]))",
        "",
    );
    assert_eq!(kimi, json!([]));
}

#[test]
fn the_direct_sonnet_review_command_asks_for_high_effort() {
    let command = python(
        "import json, sys\nfrom plangraph.routing_support.clients import build_standalone_fallback_command\n\
         print(json.dumps(build_standalone_fallback_command('claude', 'p', sys.argv[1], role='review')))",
        "claude-sonnet-5-6",
    );
    let command: Vec<&str> = command
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap())
        .collect();
    assert!(
        command.windows(2).any(|w| w == ["--effort", "high"]),
        "{command:?}"
    );
    assert!(command
        .windows(2)
        .any(|w| w == ["--model", "claude-sonnet-5-6"]));
}
