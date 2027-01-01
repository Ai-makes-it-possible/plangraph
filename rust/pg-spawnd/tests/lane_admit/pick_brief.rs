//! Regression for the brief sent from the booked feeder attempt to native registration.

use pg_worker_core::{
    run::chain_record_pick::{
        booking::{self, Booking, Dispatch, Pin},
        Item, Pick, Sealed, Spec,
    },
    writer_batch_input::{decode, PREFIX},
};
use serde_json::json;
use std::fs;

/// Registration accepts the dispatched brief and holds a changed instruction before any claim.
#[test]
fn native_registration_accepts_only_the_booked_dispatch_brief() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path();
    let spawner = home.join("spawner");
    let repo = home.join("repo");
    let state = booking::state(home);
    let id = "run-pick";
    let run = "run-attempt";
    let item = "demo:ONE";
    let base = "1".repeat(40);
    let base_ref = "refs/heads/main";
    let selected_status = home.join("reviews/status-run-pick/status.txt");
    let instruction = "Keep the selected item instructions.";
    let brief = format!(
        "{PREFIX}{}",
        json!({
            "items": [{"key": item, "title": "Fixture", "brief": instruction}],
            "run": {
                "name": "fixture",
                "worktree": "the run worktree",
                "base": base,
                "writer_family": "gpt",
                "status_file": selected_status,
                "push": false,
                "review_cmd": "orchestrator",
                "review_wait_seconds": 60,
                "round_cap": 2,
                "trailers": ["Plan-Item: demo:ONE"]
            }
        })
    );
    let now = chrono::Utc::now();
    let mut booked = Booking {
        sealed: Sealed::new(
            now,
            Ok(Pick {
                id: id.into(),
                items: vec![Item {
                    key: item.into(),
                    epoch: 10,
                    revision: "selected".into(),
                }],
                spec: Spec {
                    path: "docs/specs/ONE.md".into(),
                    digest: "fixture".into(),
                    commit: base.clone(),
                },
                made: now.timestamp(),
                valid_until: now.timestamp() + 60,
                wish: "demo:WISH".into(),
                card: json!({
                    "batch_id": id,
                    "item_keys": [item],
                    "repo": repo,
                    "base_ref": base_ref,
                    "run_kind": "native-codex",
                    "writer_status_path": selected_status,
                    "batch_steps": {"base": base}
                }),
                brief,
            }),
        ),
        run: run.into(),
        status: booking::status_path(&spawner, run).unwrap(),
        pins: vec![Pin {
            epoch: 10,
            revision: "selected".into(),
            definition: "fixture".into(),
        }],
        refused: false,
        unsent: true,
    };
    booked.save_dispatch(&state, Dispatch::Armed).unwrap();
    let start = json!({
        "event": "start", "run_id": run, "pick_id": id, "status_path": booked.status
    });
    fs::write(state.join("starts.jsonl"), format!("{start}\n")).unwrap();

    let dispatch = booked.brief();
    let rewritten = decode(&dispatch).unwrap().unwrap();
    assert_eq!(rewritten.run.status_file, booked.status.to_str().unwrap());
    assert_eq!(rewritten.items[0].key, item);
    assert_eq!(rewritten.items[0].brief, instruction);

    let register = |prompt| {
        // Omitting starter_pid stops the real entry point immediately after booking validation.
        let request = json!({
            "prompt": prompt,
            "card": booked.card(),
            "launch": {
                "admission_until": super::local_cutoff(180.0),
                "start": true,
                "record": {"repo": repo, "base_ref": base_ref}
            }
        });
        super::lane_request_with(&spawner, request, |command| {
            command
                .env("HOME", home)
                .env_remove("PLANGRAPH_PLACED_HOST")
                .env_remove("PLANGRAPH_PLACEMENT_REASON");
        })
        .unwrap_err()
    };
    let changed = dispatch.replace(instruction, "Changed item instructions.");
    assert_eq!(register(changed), "pick launch differs from its booking");
    assert_eq!(register(dispatch), "missing writer starter");
    assert!(!spawner.exists());
}
