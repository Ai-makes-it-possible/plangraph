//! One request for every writing verb, each checked for a process or connection under the lock.
use super::super::super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw,
};
use super::fixture::{git, interpreter, Keeper};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    os::unix::fs::PermissionsExt,
    time::{Duration, Instant},
};

/// The verbs whose request below must reach at least one process or connection.
const SPAWNING: [&str; 10] = [
    "claim",
    "claim_batch",
    "add_evidence",
    "add_evidence_router",
    "verdict",
    "release",
    "close_on_decision",
    "apply_ops",
    "close_merged_auto",
    "phase_finish",
];

static GITHUB: MethodDef = method(c"test_github_reply", github);

/// A GitHub that knows no pull request; it announces the connection the real one would open.
unsafe extern "C" fn github(reply: Raw, args: Raw) -> Raw {
    invoke(reply, args, |py, reply, _| {
        py.module("sys")?
            .method("audit", &[&py.text("socket.connect")?])?;
        Ok(Some(reply))
    })
}

/// Point the phase verbs and HTTP clients at local fixtures, before the daemon install.
fn phase_setup(py: &Python, keeper: &Keeper<'_>) -> String {
    let dir = keeper.root.path();
    let code = dir.join("code");
    let token = dir.join("github.token");
    std::fs::write(&token, "fixture\n").unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    let environ: Object<'_> = py.module("os").unwrap().attr("environ").unwrap();
    for (name, value) in [
        ("PG_PHASE_REPO_ROOT", code.to_str().unwrap()),
        ("PG_PHASE_GITHUB_REPO", "owner/fixture"),
        (
            "PG_PHASE_GITHUB_TOKEN_FILE",
            dir.join("github.token").to_str().unwrap(),
        ),
        // Nothing listens on the discard port: each client connects and is refused.
        ("PLANGRAPH_TEMPORAL_HTTP", "http://127.0.0.1:9"),
        ("PG_SEMAPHORE_URL", "http://127.0.0.1:9"),
        (
            "PG_SEMAPHORE_TOKEN_FILE",
            dir.join("github.token").to_str().unwrap(),
        ),
        ("PG_SEMAPHORE_PROJECTS", "1"),
    ] {
        environ
            .method(
                "__setitem__",
                &[&py.text(name).unwrap(), &py.text(value).unwrap()],
            )
            .unwrap();
    }
    let branch = py
        .module("plangraph.planner.phase_finish")
        .unwrap()
        .method("phase_branch", &[&py.text("demo:P").unwrap()])
        .unwrap();
    let branch = py.decode(&branch).unwrap();
    git(&code, &["branch", &branch, &keeper.sha]);
    let builtins = py.module("builtins").unwrap();
    let pulls = builtins.method("list", &[]).unwrap();
    let reply = py.arguments(&[&py.int(200).unwrap(), &pulls]).unwrap();
    py.module("plangraph.planner.github_adapter")
        .unwrap()
        .set(
            "_default_opener",
            &py.scoped_callable(&GITHUB, &reply).unwrap(),
        )
        .unwrap();
    // An answer is signalled only to an item with a recorded workflow.
    keeper
        .store
        .attr("conn")
        .unwrap()
        .method(
            "execute",
            &[&py
                .text("INSERT INTO attempts(id,key,n,exit_class,workflow_id) VALUES(1,'demo:A',1,'ok','w1')")
                .unwrap()],
        )
        .unwrap();
    // A landed part makes the automatic close check the default tip inside its transaction.
    git(
        &code,
        &[
            "commit",
            "--allow-empty",
            "-qm",
            "part",
            "-m",
            "Plan-Item-Part: demo:G",
        ],
    );
    git(&code, &["push", "-q", "origin", "main"]);
    branch
}

/// `(verb, principal, body)`, in an order that leaves each verb an item in the state it needs.
fn requests(keeper: &Keeper<'_>, branch: &str) -> Vec<(&'static str, &'static str, Value)> {
    let sha = &keeper.sha;
    let decision = json!({"id": "D-9"});
    let finish = json!({"key": "demo:P", "branch": branch, "head": sha});
    vec![
        (
            "create_items",
            "router",
            json!({"items": [{"project": "demo", "id": "NEW", "title": "t"}]}),
        ),
        ("import_items", "router", json!({"items": []})),
        (
            "edit_definition",
            "router",
            json!({"key": "demo:A", "fields": {"title": "edited"}}),
        ),
        ("set_priority", "router", json!({"key": "demo:A", "n": 3})),
        ("claim", "l1", json!({"key": "demo:A"})),
        ("claim_batch", "l1", json!({"keys": ["demo:G"]})),
        ("claim", "l1", json!({"key": "demo:I"})),
        (
            "add_evidence",
            "l1",
            json!({"key": "demo:I", "epoch": 1, "kind": "commit+ci", "ref": {"commit": sha}}),
        ),
        (
            "add_evidence_router",
            "router",
            json!({"key": "demo:I", "kind": "commit", "ref": {"sha": sha}}),
        ),
        ("submit", "l1", json!({"key": "demo:I", "epoch": 1})),
        ("phase_plan", "router", json!({"key": "demo:P"})),
        ("phase_finish", "router", finish),
        (
            "add_evidence_router",
            "router",
            json!({"key": "demo:I", "kind": "semaphore-task", "ref": {"task_id": 1, "project_id": 1}}),
        ),
        (
            "delegate",
            "l1",
            json!({"key": "demo:C", "worker": "worker"}),
        ),
        ("heartbeat", "l1", json!({"key": "demo:C", "epoch": 1})),
        (
            "heartbeat_batch",
            "l1",
            json!({"claims": [{"key": "demo:C", "epoch": 1}]}),
        ),
        (
            "add_evidence_router",
            "router",
            json!({"key": "demo:C", "kind": "commit", "ref": {"sha": sha}}),
        ),
        (
            "incident",
            "router",
            json!({"key": "demo:C", "text": "t", "evidence": "e"}),
        ),
        (
            "reconfirm",
            "router",
            json!({"key": "demo:C", "decision": "D-9"}),
        ),
        ("submit", "l1", json!({"key": "demo:C", "epoch": 1})),
        ("verdict", "reviewer", json!({"key": "demo:C", "ok": true})),
        (
            "waive_second_family",
            "router",
            json!({"key": "demo:C", "decision_id": "D-9"}),
        ),
        ("release", "l1", json!({"key": "demo:D", "epoch": 1})),
        ("requeue", "router", json!({"key": "demo:E", "reason": "r"})),
        ("record_run", "router", json!({"key": "demo:E", "run": {}})),
        ("record_spawn_attempt", "system", json!({})),
        (
            "answer",
            "router",
            json!({"key": "demo:E", "text": "t", "decision_id": "D-9"}),
        ),
        (
            "mint_run_token",
            "router",
            json!({"key": "demo:E", "role": "writer", "run_id": "r1"}),
        ),
        ("replay", "router", json!({"entries": []})),
        (
            "add_evidence_router",
            "router",
            json!({"key": "demo:F", "kind": "decision", "ref": {"id": "D-1000"}}),
        ),
        (
            "close_on_decision",
            "router",
            json!({"key": "demo:F", "decision_ref": "D-1000"}),
        ),
        (
            "close_on_decision",
            "router",
            json!({"key": "demo:E", "batch_ref": keeper.batch_ref()}),
        ),
        (
            "set_legacy_state",
            "router",
            json!({"key": "demo:B", "state": "claimed"}),
        ),
        (
            "apply_ops",
            "router",
            json!({"batch_ref": keeper.batch_ref(), "ops": [
            {"op": "add_evidence", "key": "demo:B", "kind": "decision", "ref": decision},
            {"op": "close_on_decision", "key": "demo:B"}]}),
        ),
        (
            "withdraw_review",
            "router",
            json!({"key": "demo:C", "decision_id": "D-9"}),
        ),
        (
            "reopen",
            "router",
            json!({"key": "demo:B", "reason": "r", "decision_id": "D-9"}),
        ),
        (
            "set_kind",
            "router",
            json!({"key": "demo:G", "kind": "question"}),
        ),
        (
            "set_metrics",
            "router",
            json!({"day": "2026-01-01", "items": []}),
        ),
        (
            "close_merged",
            "router",
            json!({"key": "demo:C", "decision_id": "D-9", "apply": true}),
        ),
        ("close_merged_auto", "system", json!({"refresh": "start"})),
        ("close_merged_auto", "system", json!({"apply": true})),
        (
            "cancel",
            "router",
            json!({"key": "demo:E", "reason": "D-9"}),
        ),
        (
            "rehome",
            "router",
            json!({"key": "demo:G", "new_project": "other"}),
        ),
        ("reap", "system", json!({})),
        ("migrate_descriptions", "router", json!({})),
        (
            "grant_apply",
            "router",
            json!({"principal": "l1", "project": "demo"}),
        ),
        (
            "revoke_apply",
            "router",
            json!({"principal": "l1", "project": "demo"}),
        ),
        (
            "governor_override",
            "router",
            json!({"start_kind": "k", "initiator": "i", "reason": "r", "provider": "p"}),
        ),
        ("worker_claim", "worker", json!({"card": "demo:A"})),
        ("attempts", "worker", json!({})),
        ("park", "worker", json!({})),
        ("complete", "worker", json!({})),
        ("alarms", "worker", json!({})),
        ("locks", "worker", json!({})),
        ("jev_shadow", "router", json!({})),
        ("jev_outcome", "router", json!({})),
        ("ask_question", "l1", json!({"key": "demo:A", "text": "t"})),
        (
            "answer_question",
            "router",
            json!({"question_id": 1, "text": "t"}),
        ),
        ("resignal_question", "router", json!({"question_id": 1})),
        ("ack_alarm", "router", json!({"id": 1})),
        ("ingest_host_sample", "system", json!({})),
        ("mint_host_token", "router", json!({})),
        ("revoke_host_token", "router", json!({})),
        ("post_message", "router", json!({})),
        ("ack_message", "router", json!({})),
        ("land", "router", json!({})),
        ("write_receipt", "router", json!({})),
        ("admit_seat_verdict", "router", json!({})),
        ("bind_seat_verdict", "router", json!({"key": "demo:C"})),
    ]
}

/// Let the background scan a refresh control started publish before the next request.
fn wait_for_scan(py: &Python, keeper: &Keeper<'_>) {
    let refresh = keeper.server.attr("merge_refresh").unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while py.decode(&refresh.attr("state").unwrap()).unwrap() == "running" {
        assert!(Instant::now() < deadline, "the merge scan did not finish");
        py.native(|| std::thread::sleep(Duration::from_millis(50)));
    }
}

#[test]
fn every_writing_verb_starts_no_process_or_connection_under_the_request_lock() {
    let Some((py, shims)) = interpreter(
        "verbs::every_writing_verb_starts_no_process_or_connection_under_the_request_lock",
    ) else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    let branch = phase_setup(&py, &keeper);
    keeper.install();
    let requests = requests(&keeper, &branch);
    let covered: BTreeSet<&str> = requests.iter().map(|(verb, _, _)| *verb).collect();
    let served = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .attr("WRITE_VERBS")
        .unwrap();
    let served = py
        .module("builtins")
        .unwrap()
        .method("sorted", &[&served])
        .unwrap();
    let served: Vec<String> = served.decode_json().unwrap();
    assert_eq!(covered.into_iter().collect::<Vec<_>>(), served);
    let (mut violations, mut spawned) = (Vec::new(), BTreeSet::new());
    for (verb, principal, body) in requests {
        keeper.calls();
        let (status, reply) = keeper.post(principal, verb, &body);
        if body["refresh"] == "start" {
            wait_for_scan(&py, &keeper);
        }
        if verb == "close_merged_auto" && body["apply"] == true {
            // The background scan ran its own processes and published a usable index.
            assert_eq!(reply["scan_errors"], json!({}), "{reply}");
        }
        let started = keeper.calls();
        let held = keeper.under_lock();
        println!(
            "{verb} {status} calls={} under_lock={} {}",
            started.len(),
            held.len(),
            reply.to_string().chars().take(160).collect::<String>()
        );
        assert_ne!(status, 500, "{verb}: {reply}");
        if verb == "answer_question" {
            // The signal was sent: the recorder did not swallow or skip the connection.
            assert_eq!(reply["signal"]["status"], "failed", "{reply}");
        }
        if !started.is_empty() {
            spawned.insert(verb);
        }
        violations.extend(held.into_iter().map(|seen| format!("{verb}: {seen}")));
    }
    assert!(violations.is_empty(), "{violations:#?}");
    let silent: Vec<_> = SPAWNING
        .iter()
        .filter(|verb| !spawned.contains(*verb))
        .collect();
    assert!(silent.is_empty(), "verbs that started nothing: {silent:?}");
}
