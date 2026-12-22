//! Each writing verb's requests and what each of them must do.
use super::super::fixture::Keeper;
use super::Expect::{self, Done, Locked, Rechecks, Refused, Starts};
use serde_json::{json, Value};

pub(super) type Row = (&'static str, &'static str, Value, Expect);

/// The requests, in an order that leaves each verb an item in the state it needs.
pub(super) fn requests(keeper: &Keeper<'_>, branch: &str) -> Vec<Row> {
    let sha = &keeper.sha;
    let short = &sha[..12];
    let mut rows: Vec<Row> = vec![
        (
            "create_items",
            "router",
            json!({"items": [{"project": "demo", "id": "NEW", "title": "new",
            "done_criteria": "c", "under": "demo:GOAL", "evidence_kinds": ["any"]}]}),
            Done,
        ),
        ("import_items", "router", json!({"items": []}), Done),
        (
            "edit_definition",
            "router",
            json!({"key": "demo:A", "fields": {"title": "edited"}}),
            Done,
        ),
        (
            "set_priority",
            "router",
            json!({"key": "demo:A", "n": 3}),
            Done,
        ),
        ("claim", "l1", json!({"key": "demo:A"}), Starts),
        ("claim_batch", "l1", json!({"keys": ["demo:G"]}), Starts),
        ("claim", "l1", json!({"key": "demo:I"}), Starts),
        (
            "add_evidence",
            "l1",
            json!({"key": "demo:I", "epoch": 1, "kind": "commit+ci",
            "ref": {"commit": sha}}),
            Starts,
        ),
        (
            "add_evidence_router",
            "router",
            json!({"key": "demo:I", "kind": "commit",
            "ref": {"sha": sha}}),
            Starts,
        ),
        ("submit", "l1", json!({"key": "demo:I", "epoch": 1}), Done),
        (
            "add_evidence_router",
            "router",
            json!({"key": "demo:I", "kind": "semaphore-task",
            "ref": {"task_id": 1, "project_id": 1, "template": 1,
                    "readable": "http://127.0.0.1/task"}}),
            Starts,
        ),
        ("phase_plan", "router", json!({"key": "demo:P"}), Done),
        (
            "phase_finish",
            "router",
            json!({"key": "demo:P", "branch": branch, "head": sha}),
            Locked,
        ),
        (
            "delegate",
            "l1",
            json!({"key": "demo:C", "worker": "worker"}),
            Done,
        ),
        (
            "heartbeat",
            "l1",
            json!({"key": "demo:C", "epoch": 1}),
            Done,
        ),
        (
            "heartbeat_batch",
            "l1",
            json!({"claims": [{"key": "demo:C", "epoch": 1}]}),
            Done,
        ),
        (
            "add_evidence_router",
            "router",
            json!({"key": "demo:C", "kind": "commit",
            "ref": {"sha": sha}}),
            Starts,
        ),
        (
            "incident",
            "router",
            json!({"key": "demo:C", "text": "t",
            "evidence": "https://example.invalid/1"}),
            Done,
        ),
        (
            "reconfirm",
            "router",
            json!({"key": "demo:C", "decision": "D-9"}),
            Starts,
        ),
        (
            "record_run",
            "spawner",
            json!({"key": "demo:C",
            "run": {"run_id": "r1", "phase": "started"}}),
            Done,
        ),
        ("submit", "l1", json!({"key": "demo:C", "epoch": 1}), Done),
        (
            "waive_second_family",
            "router",
            json!({"key": "demo:L", "decision_id": "D-33"}),
            Starts,
        ),
        (
            "verdict",
            "reviewer",
            json!({"key": "demo:C", "ok": true}),
            Starts,
        ),
        (
            "release",
            "l1",
            json!({"key": "demo:D", "epoch": 1}),
            Starts,
        ),
        (
            "attempts",
            "worker",
            json!({"card": "demo:O", "n": 1, "exit_class": "ok"}),
            Done,
        ),
        (
            "alarms",
            "worker",
            json!({"card": "demo:O", "reason": "r"}),
            Done,
        ),
        (
            "park",
            "worker",
            json!({"card": "demo:O", "tier": "t", "exit_class": "check_fail",
            "epoch": 1}),
            Done,
        ),
        (
            "requeue",
            "router",
            json!({"key": "demo:O", "reason": "r"}),
            Done,
        ),
        (
            "complete",
            "worker",
            json!({"card": "demo:Q", "merged_sha": short}),
            Done,
        ),
        (
            "locks/repo/acquire",
            "worker",
            json!({"owner": "o", "ttl_s": 60}),
            Done,
        ),
        (
            "record_spawn_attempt",
            "system",
            json!({"attempt_id": "a1", "role": "implement",
            "host": "h", "plan_hash": "0".repeat(64), "started": 1, "ended": 2,
            "exit_class": "ok", "route": {"eligible_n": 0, "rejected": [], "top5": [],
            "chosen": null, "explore": false, "pin": false,
            "baselines": {"static_v0": null, "strongest": null, "cheapest": null}}}),
            Starts,
        ),
        (
            "answer",
            "router",
            json!({"key": "demo:K", "text": "t", "decision_id": "D-32"}),
            Starts,
        ),
    ];
    rows.extend(more_requests(keeper));
    rows
}

fn more_requests(keeper: &Keeper<'_>) -> Vec<Row> {
    let jev = json!({"card": "demo:A", "attempt": 1, "decision_id": "D-9",
        "input_hash": "0".repeat(64), "kind": "harness", "rule_answer": "x",
        "jev_answer": "y", "status": "ok"});
    vec![
        (
            "mint_run_token",
            "router",
            json!({"key": "demo:E", "role": "writer", "run_id": "r9"}),
            Refused(400, "evidence_unverified"),
        ),
        (
            "replay",
            "router",
            json!({"entries": []}),
            Refused(403, "forbidden"),
        ),
        (
            "write_receipt",
            "router",
            json!({}),
            Refused(400, "validation"),
        ),
        (
            "admit_seat_verdict",
            "router",
            json!({}),
            Refused(403, "forbidden"),
        ),
        (
            "bind_seat_verdict",
            "router",
            json!({"key": "demo:C"}),
            Refused(403, "forbidden"),
        ),
        (
            "ingest_host_sample",
            "system",
            json!({}),
            Refused(403, "forbidden"),
        ),
        ("mint_host_token", "router", json!({"host_id": "h1"}), Done),
        ("revoke_host_token", "router", json!({"token_id": 1}), Done),
        (
            "post_message",
            "router",
            json!({"from": "router", "to": "l1", "body": {"x": 1}}),
            Done,
        ),
        ("ack_message", "l1", json!({"seq": 1}), Done),
        (
            "add_evidence_router",
            "router",
            json!({"key": "demo:F", "kind": "decision",
            "ref": {"id": "D-1000"}}),
            Starts,
        ),
        (
            "close_on_decision",
            "router",
            json!({"key": "demo:F", "decision_ref": "D-1000"}),
            Starts,
        ),
        (
            "close_on_decision",
            "router",
            json!({"key": "demo:T", "batch_ref": keeper.batch_ref()}),
            Starts,
        ),
        (
            "set_legacy_state",
            "router",
            json!({"key": "demo:B", "state": "claimed"}),
            Done,
        ),
        (
            "apply_ops",
            "router",
            json!({"batch_ref": keeper.batch_ref(), "ops": [
            {"op": "add_evidence", "key": "demo:B", "kind": "decision", "ref": {"id": "D-9"}},
            {"op": "close_on_decision", "key": "demo:B"}]}),
            Starts,
        ),
        (
            "withdraw_review",
            "router",
            json!({"key": "demo:M", "decision_id": "D-30"}),
            Starts,
        ),
        (
            "reopen",
            "router",
            json!({"key": "demo:N", "reason": "r", "decision_id": "D-9"}),
            Starts,
        ),
        (
            "set_kind",
            "router",
            json!({"key": "demo:H", "kind": "question"}),
            Done,
        ),
        (
            "set_metrics",
            "router",
            json!({"day": "2026-01-01",
            "items": [{"metric": "m", "value": 1}]}),
            Done,
        ),
        (
            "close_merged",
            "router",
            json!({"key": "demo:R", "decision_id": "D-40",
            "apply": true}),
            Starts,
        ),
        (
            "close_merged_auto",
            "system",
            json!({"refresh": "start"}),
            Starts,
        ),
        (
            "close_merged_auto",
            "system",
            json!({"apply": true}),
            Rechecks,
        ),
        (
            "cancel",
            "router",
            json!({"key": "demo:E", "reason": "r"}),
            Done,
        ),
        (
            "rehome",
            "router",
            json!({"key": "demo:J", "new_project": "other"}),
            Done,
        ),
        ("reap", "system", json!({}), Done),
        ("migrate_descriptions", "router", json!({}), Done),
        (
            "grant_apply",
            "router",
            json!({"principal": "l1", "project": "demo"}),
            Done,
        ),
        (
            "revoke_apply",
            "router",
            json!({"principal": "l1", "project": "demo"}),
            Done,
        ),
        (
            "governor_override",
            "router",
            json!({"start_kind": "planner", "initiator": "agent",
            "reason": "r", "provider": "p"}),
            Done,
        ),
        ("worker_claim", "worker", json!({"card": "demo:S"}), Starts),
        ("jev_shadow", "router", jev, Done),
        (
            "jev_outcome",
            "router",
            json!({"card": "demo:A", "outcome": "ok"}),
            Done,
        ),
        (
            "ask_question",
            "l1",
            json!({"key": "demo:A", "text": "t"}),
            Done,
        ),
        (
            "answer_question",
            "router",
            json!({"question_id": 1, "text": "t"}),
            Locked,
        ),
        (
            "resignal_question",
            "router",
            json!({"question_id": 1}),
            Locked,
        ),
        ("ack_alarm", "router", json!({"alarm_id": 1}), Done),
        (
            "land",
            "router",
            json!({"repo": "owner/fixture", "action": "acquire", "owner": "lander"}),
            Done,
        ),
    ]
}
