use super::*;

/// Build a stored pick with a matching immutable input.
fn fixture_pick(id: &str, at: i64) -> Saved {
    let created = now(at).unwrap();
    let input = Input {
        card: json!({}),
        brief: String::new(),
    };
    let (card_digest, brief_digest) = input.digests();
    Saved {
        receipt: Receipt {
            common: Common {
                schema: chain_record::SCHEMA,
                batch_id: id.into(),
                writer_run_id: id.into(),
                repository: "demo/project".into(),
                items: vec![Item {
                    key: "demo:ONE".into(),
                    revision: "first".into(),
                }],
                time: created,
                attempt: 1,
                state: "picked".into(),
                reason: None,
            },
            detail: Pick {
                wish: json!("WISH-TRIAL"),
                card_digest,
                brief_digest,
                created,
                expires: created + Duration::hours(1),
                start_given_by: String::new(),
                item_start_digest: None,
                batch_steps_digest: None,
                previous_unstarted_run: None,
            },
        },
        input,
    }
}

/// A blocked owner query uses the remaining feeder window, even late in a launch.
#[cfg(unix)]
#[test]
fn pick_recovery_respects_the_feeder_hard_deadline() {
    use super::super::{
        adapters::{Adapters, Env, Keeper},
        deadline::Deadlines,
    };
    use std::time::{Duration, Instant};

    let root = tempfile::tempdir().unwrap();
    let query = root.path().join("owner-query");
    pg_worker_core::executable_test_support::write_executable(
        &query,
        b"#!/bin/sh\n/bin/sleep 3\nprintf '{\"local\":{\"rows\":[],\"more\":false},\"hosts\":{}}'\n",
    );
    let env = Env::from([("PLANGRAPH_PYTHON".into(), query.to_str().unwrap().into())]);
    let adapter = Adapters {
        keeper: Keeper { env: &env },
        env: &env,
        repo: root.path().into(),
        state: root.path().into(),
        host: String::new(),
        gate: None,
    };
    let now = Instant::now();
    let _deadline = Deadlines {
        work: now,
        launch: now,
        hard: now + Duration::from_secs(1),
    }
    .install();
    assert_eq!(
        adapter
            .recover_pick(&fixture_pick("run-pick", 1_800_000_000))
            .err()
            .as_deref(),
        Some("pick_admission_unavailable"),
    );
}

/// Timer publication respects the same waiting-pick lock as an explicit start.
#[test]
fn waiting_pick_publication_reports_the_shared_lock_error() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path();
    fs::create_dir(state.join("waiting-pick.plangraph-lock")).unwrap();
    let inventory = json!({"items":[]});
    let snapshot = Prerequisites::read(&inventory).unwrap();
    assert_eq!(
        record(
            state,
            state,
            1_800_000_000,
            &inventory,
            &snapshot,
            &json!({})
        )
        .unwrap_err(),
        lock(state).unwrap_err(),
    );
}

/// A definitely unsent attempt does not authorize the next start.
#[test]
fn retry_has_its_own_authorization() {
    let state = tempfile::tempdir().unwrap();
    let at = 1_800_000_000;
    let mut saved = fixture_pick("run-pick", at);
    write_receipt(state.path(), &saved.receipt).unwrap();
    let steps = json!({"batch_key":"run-pick"});
    saved
        .begin(state.path(), "first-giver", at + 1, &steps)
        .unwrap();
    saved.defer(state.path(), true, "kill_switch").unwrap();
    saved
        .begin(state.path(), "second-giver", at + 2, &steps)
        .unwrap();
    let receipt = saved.record_for_run("run-writer");
    assert_eq!(receipt.detail.start_given_by, "second-giver");
    assert_eq!(receipt.common.time, now(at + 2).unwrap());
}

/// Only an active pick bars a forwarded dispatch for another ID.
#[test]
fn current_pick_requires_live_unsettled_state() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path();
    let pointer = state.join(CURRENT);
    let at = Utc::now().timestamp();
    let write_waiting = |saved: &Saved| {
        write_receipt(state, &saved.receipt).unwrap();
        write_json(&file(state, saved.id(), INPUT).unwrap(), &saved.input).unwrap();
        write_json(&pointer, &saved.id()).unwrap();
    };
    write_waiting(&fixture_pick("run-expired", at - 3601));
    assert!(!has_current_pick(state).unwrap());

    let terminal_holds = ["refused", "expired"].map(|terminal| {
        let mut saved = fixture_pick(&format!("run-terminal{terminal}"), at);
        saved.receipt.common.state = terminal.into();
        saved.receipt.common.reason = Some("fixture terminal decision".into());
        write_waiting(&saved);
        assert!(saved.receipt.detail.expires > Utc::now());
        assert!(saved.answer(state).unwrap().is_none());
        has_current_pick(state).unwrap()
    });
    assert_eq!(terminal_holds, [false, false]);

    let mut saved = fixture_pick("run-current", at - 1);
    write_waiting(&saved);
    assert!(has_current_pick(state).unwrap());
    saved.begin(state, "fixture-giver", at, &json!({})).unwrap();
    assert!(has_current_pick(state).unwrap());
    saved.link(state, "run-writer", "fixture-owner").unwrap();
    assert!(!has_current_pick(state).unwrap());

    fs::write(&pointer, b"invalid json").unwrap();
    assert_eq!(
        has_current_pick(state).unwrap_err(),
        "waiting pick unreadable"
    );
}
