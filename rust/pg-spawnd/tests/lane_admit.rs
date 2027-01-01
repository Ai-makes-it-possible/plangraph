//! The lane guard at the launch boundary: the `lane-admit` verb, the Python `native_spawn` that
//! calls it on the host that runs the writer, and the record a launch publishes from its card.
#![cfg(unix)]
#[path = "common/binary.rs"]
mod binary;
#[cfg(target_os = "linux")]
#[path = "common/keeper_cli.rs"]
mod keeper_cli_fixture;
#[path = "../../test_support/python.rs"]
mod test_python;
use test_python::cargo_manifest;
#[path = "../../test_support/writer_proc.rs"]
mod writer_proc;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn write_run(state: &Path, id: &str, record: &Value) {
    fs::create_dir_all(state.join("runs").join(id)).unwrap();
    fs::write(
        state.join("runs").join(id).join("record.json"),
        record.to_string(),
    )
    .unwrap();
}

/// Start lane fixtures with local state and let Keeper cases supply their own environment.
fn local_lane_environment(command: &mut Command) -> &mut Command {
    writer_proc::idle(command)
        .env_remove("PLANGRAPH_SPAWN_ITEM")
        .env_remove("PG_URL")
        .env_remove("PG_TOKEN_FILE")
}

#[cfg(target_os = "linux")]
#[path = "common/admission_cutoff.rs"]
mod admission_cutoff;
#[cfg(target_os = "linux")]
use admission_cutoff::local_cutoff;

#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../../plangraph-cli/tests/feeder_safety_support/mod.rs"]
mod feeder_safety_support;

/// The feeder settles a queue continuation using the real supervisor's CPU refusal.
#[cfg(target_os = "linux")]
#[test]
fn queued_writer_cpu_refusal_settles_the_feeder_reservation() {
    use feeder_safety_support::{Feeder, FIXED_FACTS};
    use pg_worker_core::run::lifecycle;

    let feeder = Feeder::new("fixture-writer");
    let mut queued = json!({"run_id":"run-queue","role":"implement","status":"queued",
        "reason":"no_writer_place","queue_position":1,"started":1});
    let (_, start) = feeder.feed(&queued.to_string(), FIXED_FACTS);
    assert_eq!(start["decision"], "pending", "{start}");
    let card: Value =
        serde_json::from_slice(&fs::read(feeder.at("card-at-spawn")).unwrap()).unwrap();
    queued["item_key"] = card["item_key"].clone();
    queued["item_keys"] = card["item_keys"].clone();
    let state = feeder.at("spawn-state");
    let queue_path = state.join("runs/run-queue/record.json");
    lifecycle::publish(&state, &queue_path, &queued).unwrap();

    let proc = state.join("proc");
    fs::create_dir_all(proc.join("pressure")).unwrap();
    fs::write(proc.join("pressure/cpu"), "some avg60=20.00 total=1\n").unwrap();
    let mount = state.join("build");
    fs::create_dir(&mount).unwrap();
    let run = state.join("runs/run-cpu");
    let record = run.join("record.json");
    let request = run.join("native-request.json");
    fs::create_dir_all(&run).unwrap();
    fs::write(
        &request,
        json!({"record_path":record, "prompt":"Fixture writer", "card":card,
        "record":{"run_id":"run-cpu","role":"implement","run_kind":"native-codex",
            "status":"running","started":2,"repo":state,
            "item_key":card["item_key"],"item_keys":card["item_keys"]}})
        .to_string(),
    )
    .unwrap();
    let output = Command::new(binary::spawnd_env::spawnd_binary())
        .env_clear()
        .env("HOME", &state)
        .env("PLANGRAPH_PROC_ROOT", proc)
        .env("PLANGRAPH_BUILD_MOUNTS", &mount)
        .env("PG_TEST_BUILD_MOUNT", &mount)
        .arg("native-writer")
        .arg(&request)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let refused = pg_spawnd::record_file::read_json(&record).unwrap();
    assert_eq!(refused["status"], "refused", "{refused}");
    assert!(refused["ended"].is_number(), "{refused}");
    assert_eq!(
        refused["writer_status_path"], card["writer_status_path"],
        "{refused}"
    );
    assert!(refused["cargo_build"].is_null(), "{refused}");

    queued["status"] = json!("completed");
    queued["ended"] = refused["ended"].clone();
    queued["child_run_id"] = refused["run_id"].clone();
    lifecycle::publish(&state, &queue_path, &queued).unwrap();
    feeder.write("runs.json", json!({"runs":[queued, refused]}).to_string());
    for claim in ["held-11", "held-22"] {
        fs::remove_file(feeder.at(claim)).unwrap();
    }
    let (_, retry) = feeder.feed(r#"{"run_id":"run-retry","status":"running"}"#, FIXED_FACTS);
    assert_eq!(retry["decision"], "spawned", "{retry}");
    assert_eq!(retry["item_key"], card["item_key"], "{retry}");
    let writes = feeder.rows("backoff-writes");
    let settled: Vec<_> = writes.iter().filter(|row| row["op"] == "settle").collect();
    assert_eq!(settled.len(), 2, "{writes:?}");
    for row in settled {
        assert_eq!(row["attempt"], writes[0]["attempt"], "{row}");
        assert_eq!(row["outcome"], "capacity", "{row}");
        assert_eq!(row["reason"], refused["reason"], "{row}");
    }
    assert_eq!(writes[4]["op"], "reserve", "{writes:?}");
    assert_ne!(writes[4]["attempt"], writes[0]["attempt"], "{writes:?}");
}

/// The verb as the Python launch boundary calls it: JSON on stdin, the card to register on stdout.
fn lane_admit(state: &Path, prompt: &str, card: Value) -> Result<Value, String> {
    lane_admit_with(state, prompt, card, |_| {})
}

fn lane_admit_with(
    state: &Path,
    prompt: &str,
    card: Value,
    configure: impl FnOnce(&mut Command),
) -> Result<Value, String> {
    lane_request_with(state, json!({"prompt":prompt,"card":card}), configure)
}

/// Submit a lane check or registration to the actual command.
fn lane_request_with(
    state: &Path,
    request: Value,
    configure: impl FnOnce(&mut Command),
) -> Result<Value, String> {
    let checkout = request["card"]
        .get("repo")
        .is_none()
        .then(pg_worker_core::git_test_support::main_checkout);
    let mut command = Command::new(binary::spawnd());
    local_lane_environment(&mut command)
        .args(["lane-admit", "--state"])
        .arg(state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(checkout) = &checkout {
        command.current_dir(checkout.path());
    }
    configure(&mut command);
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    if output.status.success() {
        Ok(serde_json::from_slice(&output.stdout).unwrap())
    } else {
        let error = String::from_utf8(output.stderr).unwrap().trim().to_owned();
        if error
            .lines()
            .last()
            .is_some_and(|line| line.starts_with("no_writer_place:"))
        {
            assert_eq!(output.status.code(), Some(3));
        } else {
            assert_eq!(output.status.code(), Some(2));
        }
        Err(error)
    }
}

#[path = "lane_admit/claim.rs"]
mod claim;
#[path = "lane_admit/keeper.rs"]
mod keeper;
#[path = "lane_admit/pick_brief.rs"]
#[cfg(target_os = "linux")]
mod pick_brief;
#[path = "lane_admit/registration.rs"]
#[cfg(target_os = "linux")]
mod registration;

/// Refuse an unassigned launch even when the launching process has its own item.
#[test]
fn an_inherited_item_cannot_assign_a_native_writer() {
    let state = tempfile::tempdir().unwrap();
    let admit = |prompt, card| {
        lane_admit_with(state.path(), prompt, card, |command| {
            command.env("PLANGRAPH_SPAWN_ITEM", "demo:INHERITED");
        })
    };
    let error = admit("A brief without an item statement", json!({})).unwrap_err();
    assert_eq!(
        error,
        "native writer requires at least one plan item in the card or brief"
    );
    assert_eq!(fs::read_dir(state.path()).unwrap().count(), 0);

    let from_brief = admit("### demo:BRIEF | fixture", json!({})).unwrap();
    assert_eq!(from_brief["item_keys"], json!(["demo:BRIEF"]));
    assert_eq!(from_brief["item_key"], "demo:BRIEF");
    let from_card = admit(
        "A brief without an item statement",
        json!({"item":"demo:CARD"}),
    )
    .unwrap();
    assert_eq!(from_card["item_keys"], json!(["demo:CARD"]));
    assert!(pg_spawnd::lane_guard::record_keys(&from_card).contains("demo:CARD"));
}

/// What the spawner and the supervisor publish for an admitted launch: the record the production
/// `annotate_item` writes from the card, then the mark and the saved brief the supervisor adds.
fn register(state: &Path, id: &str, prompt: &str, card: &Value) {
    let mut python = local_lane_environment(&mut test_python::command())
        .args([
            "-c",
            "import json, sys\nfrom plangraph.spawner.item_key import annotate_item\n\
             record = dict(run_id=sys.argv[1], status='running', role='implement')\n\
             annotate_item(record, json.load(sys.stdin))\nprint(json.dumps(record))",
            id,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    python
        .stdin
        .take()
        .unwrap()
        .write_all(card.to_string().as_bytes())
        .unwrap();
    let output = python.wait_with_output().unwrap();
    assert!(output.status.success());
    let mut record: Value = serde_json::from_slice(&output.stdout).unwrap();
    pg_spawnd::lane_guard::publish_marker(&json!({"card":card}), &mut record);
    let brief = pg_spawnd::batch_writer_brief::render(prompt).unwrap();
    record["manifest"] = json!({"brief": brief});
    write_run(state, id, &record);
}

fn launch(state: &Path, id: &str, prompt: &str, card: Value) -> Result<(), String> {
    let admitted = lane_admit(state, prompt, card)?;
    register(state, id, prompt, &admitted);
    Ok(())
}

fn typed(items: Value) -> String {
    let mut input: Value = serde_json::from_str(
        include_str!("fixtures/batch-writer-input.txt")
            .replace("\r\n", "\n")
            .strip_prefix("PLANGRAPH-BATCH-INPUT-V1\n")
            .unwrap(),
    )
    .unwrap();
    input["items"] = items;
    format!("PLANGRAPH-BATCH-INPUT-V1\n{input}")
}

#[test]
fn the_verb_admits_free_keys_into_the_card_and_refuses_held_ones_naming_the_run() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    write_run(
        state.path(),
        "run-held",
        &json!({"status":"running","role":"implement","item_key":"demo:HELD"}),
    );
    let card = json!({"run_kind":"native-codex","repo":repo.path(),"lane_admitted":false});
    let admitted = lane_admit(state.path(), "### demo:FREE | t\nWhy: x\n", card.clone()).unwrap();
    assert_eq!(admitted["item_keys"], json!(["demo:FREE"]));
    assert_eq!(admitted["lane_admitted"], true);
    let error = lane_admit(
        state.path(),
        "### demo:FREE | t\n",
        json!({"item":"demo:HELD"}),
    )
    .unwrap_err();
    assert!(
        error.starts_with("lane_collision: demo:HELD is held by live lane run-held"),
        "{error}"
    );
    let members: Vec<String> = (0..51).map(|n| format!("demo:K{n}")).collect();
    let error = lane_admit(state.path(), "x", json!({"item_keys":members})).unwrap_err();
    assert!(error.starts_with("lane_too_many_keys:"), "{error}");
    write_run(state.path(), "run-odd", &json!({"role":"implement"}));
    let error = lane_admit(state.path(), "### demo:FREE | t\n", card).unwrap_err();
    assert!(
        error.starts_with("lane_unreadable:") && error.contains("run-odd"),
        "{error}"
    );
}

#[test]
fn a_registered_run_holds_every_admitted_member_and_a_trailing_colon_key() {
    let state = tempfile::tempdir().unwrap();
    let prompt = "Brief\n### demo:ITEM:detail | t\nWhy: x\n### demo:SECOND | t\nWhy: y\n";
    launch(
        state.path(),
        "run-a",
        prompt,
        json!({"item_key":"demo:CARD:"}),
    )
    .unwrap();
    for key in ["demo:ITEM:detail", "demo:SECOND", "demo:CARD:"] {
        let error = launch(
            state.path(),
            "run-b",
            &format!("### {key} | t\n"),
            json!({}),
        )
        .unwrap_err();
        assert!(
            error.contains(&format!("{key} is held by live lane run-a")),
            "{error}"
        );
    }
    launch(
        state.path(),
        "run-c",
        "### demo:ITEM | t\n",
        json!({"item_key":"demo:CARD"}),
    )
    .unwrap();
}

#[test]
fn native_mcp_typed_batch_body_does_not_claim_an_unassigned_key() {
    // A launch through the verb, the production record writer, the supervisor's mark and its
    // saved (rendered) brief: the body heading is in the saved brief and still holds nothing.
    let state = tempfile::tempdir().unwrap();
    let prompt = typed(json!([{"key":"demo:MEMBER","title":"t",
        "brief":"Why: x\n### demo:BODYONLY | a heading inside the item body\nBody of the section.\n"}]));
    launch(
        state.path(),
        "run-a",
        &prompt,
        json!({"lane_admitted":true}),
    )
    .unwrap();
    let saved: Value = serde_json::from_str(
        &fs::read_to_string(state.path().join("runs/run-a/record.json")).unwrap(),
    )
    .unwrap();
    assert!(saved["manifest"]["brief"]
        .as_str()
        .unwrap()
        .contains("### demo:BODYONLY"));
    assert_eq!(saved["item_keys"], json!(["demo:MEMBER"]));
    assert_eq!(saved["lane_admitted"], true);
    launch(state.path(), "run-b", "### demo:BODYONLY | t\n", json!({})).unwrap();
    let error = launch(state.path(), "run-c", "### demo:MEMBER | t\n", json!({})).unwrap_err();
    assert!(
        error.contains("demo:MEMBER is held by live lane run-a"),
        "{error}"
    );
}

#[test]
fn a_public_card_mark_cannot_hide_the_keys_of_the_launch() {
    let state = tempfile::tempdir().unwrap();
    let card = json!({"lane_admitted":true,"item_keys":[]});
    launch(state.path(), "run-a", "### demo:ONE | t\n", card).unwrap();
    let error = launch(state.path(), "run-b", "### demo:ONE | t\n", json!({})).unwrap_err();
    assert!(error.contains("held by live lane run-a"), "{error}");
}

/// Drive `overflow.native_spawn`, the launch boundary, against the real binary. It stops right
/// after the admission: prints the refusal text, or `ADMITTED` and the keys put into the card.
fn native_spawn(state: &Path, prompt: &str, card: &Value) -> String {
    native_spawn_with(state, prompt, card, json!({}))
}

fn native_spawn_with(state: &Path, prompt: &str, card: &Value, options: Value) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = local_lane_environment(&mut test_python::command())
        .current_dir(&root)
        .env("NATIVE_BINARY", binary::spawnd())
        .env("STATE", state)
        .env("PROMPT", prompt)
        .env("CARD", card.to_string())
        .env("OPTIONS", options.to_string())
        .args(["-c", r#"
import asyncio, json, os
from pathlib import Path
from unittest.mock import AsyncMock, patch
from plangraph.routing_errors import SpawnRefused
from plangraph.spawner import overflow
from plangraph.spawner.service import SpawnService
service = SpawnService(state=Path(os.environ['STATE']))
card, options = json.loads(os.environ['CARD']), dict(json.loads(os.environ['OPTIONS']), prompt=os.environ['PROMPT'])
real = overflow.lane_admit
probe = AsyncMock(returncode=0)
probe.communicate.return_value = (b'{"tool_path":"fixture","resolved_tools":{},"sandbox_ok":true}', b'')
class Admitted(Exception):
    pass
def stop_after_admission(*args, **kwargs):
    raise Admitted(json.dumps(real(*args, **kwargs)))
async def inline(function, *args, **kwargs):
    return function(*args, **kwargs)
try:
    with patch('plangraph.fleet_snapshot._projection_binary', return_value=os.environ['NATIVE_BINARY']), \
         patch.object(overflow, 'native_repo', return_value=Path('/')), \
         patch.object(overflow, 'native_writer_profile', return_value={'writer_places': 1}), \
         patch('asyncio.to_thread', inline), \
         patch('asyncio.create_subprocess_exec', return_value=probe), \
         patch.object(overflow, 'lane_admit', stop_after_admission):
        asyncio.run(overflow.native_spawn(service, card, options))
except Admitted as exc:
    print('ADMITTED', exc)
except (SpawnRefused, ValueError) as exc:
    print(exc)
"#])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn native_spawn_refuses_card_only_held_key_naming_the_lane_before_any_run() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    write_run(
        state.path(),
        "run-held",
        &json!({"status":"running","role":"implement","item_key":"demo:HELD"}),
    );
    // The brief names no held key: only the card's batch members carry demo:HELD.
    let card = json!({"run_kind":"native-codex","repo":repo.path(),"item_keys":["demo:OTHER","demo:HELD"]});
    let text = native_spawn(state.path(), "### demo:OTHER | free\nWhy: x\n", &card);
    assert!(
        text.contains("demo:HELD is held by live lane run-held"),
        "{text}"
    );
    let mut runs: Vec<_> = fs::read_dir(state.path().join("runs"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    runs.sort();
    assert_eq!(runs, ["run-held"]);
}

#[test]
fn native_spawn_admits_on_its_own_hosts_state_only() {
    // A holder in some other state (the MCP host's, when placement sends the launch elsewhere)
    // is not read: admission uses the state of the service that launches.
    let mcp_host = tempfile::tempdir().unwrap();
    write_run(
        mcp_host.path(),
        "run-held",
        &json!({"status":"running","role":"implement","item_key":"demo:HELD"}),
    );
    let target = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let card = json!({"run_kind":"native-codex","repo":repo.path(),"item_key":"demo:HELD"});
    let text = native_spawn(target.path(), "### demo:HELD | t\n", &card);
    let card: Value = serde_json::from_str(text.strip_prefix("ADMITTED ").expect(&text)).unwrap();
    assert_eq!(card["item_keys"], json!(["demo:HELD"]));
    assert_eq!(card["lane_admitted"], true);
}

fn tree(state: &Path) -> Vec<String> {
    let mut names = Vec::new();
    let mut stack = vec![state.to_owned()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            names.push(entry.path().display().to_string());
            if entry.path().is_dir() {
                stack.push(entry.path());
            }
        }
    }
    names.sort();
    names
}

#[test]
fn unsupported_dry_run_creates_no_claim_and_no_run() {
    // A keyed dry run over malformed run state stops at the dry-run refusal, before the
    // admission reads the state, and creates nothing.
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    write_run(state.path(), "run-odd", &json!({"role":"implement"}));
    let before = tree(state.path());
    let card = json!({"run_kind":"native-codex","repo":repo.path(),"item_key":"demo:HELD"});
    let text = native_spawn_with(
        state.path(),
        "### demo:HELD | t\n",
        &card,
        json!({"dry_run":true}),
    );
    assert!(text.contains("dry-run is not supported"), "{text}");
    assert_eq!(tree(state.path()), before);
}

#[test]
fn a_refused_launch_option_never_reaches_admission_on_any_door() {
    // The state is malformed: an admitted request would be refused as lane_unreadable.
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    write_run(state.path(), "run-odd", &json!({"role":"implement"}));
    let before = tree(state.path());
    for (extra, expected) in [
        (json!({"push_ref":"main"}), "push_ref must name refs/heads/"),
        (
            json!({"review_leg":"bad leg!","review_override_reason":"a reason long enough"}),
            "review_leg_invalid",
        ),
        (json!({"effort":"xhigh"}), "effort_needs_decision"),
    ] {
        let mut card = json!({"run_kind":"native-codex","repo":repo.path(),"item_key":"demo:K"});
        card.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let error = lane_admit(state.path(), "### demo:K | t\n", card.clone()).unwrap_err();
        assert!(
            error.contains(expected) && !error.contains("lane_"),
            "{error}"
        );
        let text = native_spawn(state.path(), "### demo:K | t\n", &card);
        assert!(text.contains(expected) && !text.contains("lane_"), "{text}");
    }
    assert_eq!(tree(state.path()), before);
}

#[test]
fn a_valid_near_limit_card_stays_admissible_after_the_keys_are_attached() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let mut card = json!({"run_kind":"native-codex","repo":repo.path(),"note":""});
    let base = card.to_string().len();
    card["note"] = json!("x".repeat(24000 - base - 4));
    assert!(card.to_string().len() <= 24000);
    let admitted = lane_admit(state.path(), "### demo:BIG | t\nWhy: x\n", card).unwrap();
    assert_eq!(admitted["item_keys"], json!(["demo:BIG"]));
    assert!(admitted.to_string().len() > 24000);
}

/// Drive `seat_spawn._open_queue` against the real binary. Prints the queued record, or the
/// refusal text of the options or the lane check.
fn open_queue(state: &Path, prompt: &str, card: &Value, options: Value) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = local_lane_environment(&mut test_python::command())
        .current_dir(&root)
        .env("NATIVE_BINARY", binary::spawnd())
        .env("STATE", state)
        .env("PROMPT", prompt)
        .env("CARD", card.to_string())
        .env("OPTIONS", options.to_string())
        .args(["-c", r#"
import json, os
from pathlib import Path
from unittest.mock import AsyncMock, patch
from plangraph.routing_errors import SpawnRefused
from plangraph.spawner import overflow, seat_spawn
from plangraph.spawner.service import SpawnService
service = SpawnService(state=Path(os.environ['STATE']))
card, options = json.loads(os.environ['CARD']), dict(json.loads(os.environ['OPTIONS']), prompt=os.environ['PROMPT'])
try:
    with patch('plangraph.fleet_snapshot._projection_binary', return_value=os.environ['NATIVE_BINARY']):
        record = seat_spawn._open_queue(service, options.get('role'), overflow.Decision(None, 'no room'), 60, 'local', card, options)
    print('QUEUED', json.dumps(record))
except (SpawnRefused, ValueError) as exc:
    print(exc)
"#])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn a_queued_native_launch_publishes_its_admitted_keys_and_a_second_dispatch_meets_them() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    // The key only the brief names: the queue record must carry it, not just the card's key.
    let card = json!({"run_kind":"native-codex","repo":repo.path(),"item_key":"demo:CARD"});
    let text = open_queue(
        state.path(),
        "### demo:BRIEFONLY | t\nWhy: x\n",
        &card,
        json!({"role":"implement"}),
    );
    let queued: Value = serde_json::from_str(text.strip_prefix("QUEUED ").expect(&text)).unwrap();
    assert_eq!(queued["status"], "queued");
    assert_eq!(queued["item_keys"], json!(["demo:BRIEFONLY", "demo:CARD"]));
    for key in ["demo:BRIEFONLY", "demo:CARD"] {
        let error = lane_admit(state.path(), &format!("### {key} | t\n"), json!({})).unwrap_err();
        assert!(
            error.contains(&format!(
                "{key} is held by live lane {}",
                queued["run_id"].as_str().unwrap()
            )),
            "{error}"
        );
    }
    // The second queueing of a held key is refused before it publishes a record of its own.
    let text = open_queue(
        state.path(),
        "### demo:BRIEFONLY | t\n",
        &card,
        json!({"role":"implement"}),
    );
    assert!(
        text.contains("demo:BRIEFONLY is held by live lane run-"),
        "{text}"
    );
    assert_eq!(fs::read_dir(state.path().join("runs")).unwrap().count(), 1);
}

#[test]
fn a_native_request_with_invalid_options_is_refused_at_the_queue_before_any_run_state_is_read() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    write_run(state.path(), "run-odd", &json!({"role":"implement"}));
    let before = tree(state.path());
    let card = json!({"run_kind":"native-codex","repo":repo.path(),"item_key":"demo:K"});
    for (options, expected) in [
        (
            json!({"role":"review"}),
            "native-codex requires implement role",
        ),
        (
            json!({"role":"implement","cwd":"/elsewhere"}),
            "native-codex requires implement role",
        ),
        (
            json!({"role":"implement","dry_run":true}),
            "dry-run is not supported",
        ),
    ] {
        let text = open_queue(state.path(), "### demo:K | t\n", &card, options);
        assert!(text.contains(expected) && !text.contains("lane_"), "{text}");
    }
    assert_eq!(tree(state.path()), before);
}
