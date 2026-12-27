use super::*;
use std::{cell::Cell, io};

type PublicationHook = fn(&Path) -> io::Result<()>;
thread_local! {
    static AFTER_PUBLICATION: Cell<Option<PublicationHook>> = const { Cell::new(None) };
}

/// Run a one-shot effect after publishing the dispatch receipt but before sealing returns.
pub(super) fn after_dispatch_publication(state: &Path) -> io::Result<()> {
    AFTER_PUBLICATION.take().map_or(Ok(()), |hook| hook(state))
}

/// Create the operator's stop file during the receipt write.
fn stop_during_seal(state: &Path) -> io::Result<()> {
    fs::write(state.join(".config/plangraph/feeder.off"), [])
}

/// Simulate a directory sync reporting an error after the receipt rename succeeded.
fn fail_sync_after_publication(_: &Path) -> io::Result<()> {
    Err(io::Error::other("fixture directory sync failed"))
}

/// Both unsent outcomes return the pick and its booking, then allow a fresh launch.
#[cfg(unix)]
fn assert_sealing_is_retryable(hook: PublicationHook, expected: &str) {
    use super::super::{
        adapters::{Adapters, Env, Keeper},
        start_record,
    };
    use pg_worker_core::executable_test_support::write_script;

    let root = tempfile::tempdir().unwrap();
    let state = root.path();
    fs::create_dir_all(state.join(".config/plangraph")).unwrap();
    let spawner = write_script(
        state,
        "spawn-fixture",
        "#!/bin/sh\nprintf 'spawn\\n' >> spawns\nprintf '{\"status\":\"running\",\"run_id\":\"run-writer\"}'\n",
    );
    let env = Env::from([("PLANGRAPH_PYTHON".into(), spawner.display().to_string())]);
    let adapter = Adapters {
        keeper: Keeper { env: &env },
        env: &env,
        repo: state.into(),
        state: state.into(),
        host: String::new(),
        gate: None,
    };
    let at = 1_800_000_000;
    let mut pick = fixture_pick("run-pick", at);
    pick.input.card["writer_status_path"] = json!(state.join("writer-status"));
    (
        pick.receipt.detail.card_digest,
        pick.receipt.detail.brief_digest,
    ) = pick.input.digests();
    write_receipt(state, &pick.receipt).unwrap();
    write_json(&file(state, pick.id(), INPUT).unwrap(), &pick.input).unwrap();
    pick.begin(state, "first-giver", at, &json!({})).unwrap();
    start_record::start(
        state,
        at,
        pick.status_path().unwrap(),
        json!({"pick_attempt":pick.receipt.common.attempt}),
    )
    .unwrap();

    AFTER_PUBLICATION.set(Some(hook));
    let result = adapter.launch_pick(state, &json!({}), &mut pick);
    assert!(!state.join("spawns").exists());
    assert!(matches!(result, Err(PickFailure::Unsent(ref reason)) if reason == expected));
    assert_eq!(
        Saved::read(state, pick.id())
            .unwrap()
            .unwrap()
            .receipt
            .common
            .state,
        "dispatching"
    );
    pick.withdraw_unsent(state, at).unwrap();
    assert_eq!(
        start_record::starts_last_hour(&start_record::records(state).unwrap(), at),
        0
    );
    let mut pick = Saved::read(state, pick.id()).unwrap().unwrap();
    assert_eq!(pick.receipt.common.state, "picked");

    let marker = state.join(".config/plangraph/feeder.off");
    if marker.exists() {
        fs::remove_file(marker).unwrap();
    }
    pick.begin(state, "second-giver", at + 1, &json!({}))
        .unwrap();
    assert!(adapter.launch_pick(state, &json!({}), &mut pick).is_ok());
    assert_eq!(fs::read_to_string(state.join("spawns")).unwrap(), "spawn\n");
}

/// An operator stop during sealing must prevent the subprocess and return the booking.
#[cfg(unix)]
#[test]
fn pick_sealing_checks_a_new_stop_file() {
    assert_sealing_is_retryable(stop_during_seal, "kill_switch");
}

/// A failed post-rename sync must withdraw the attempt visible on disk.
#[cfg(unix)]
#[test]
fn pick_sealing_recovers_from_a_failed_sync() {
    assert_sealing_is_retryable(fail_sync_after_publication, "pick receipt write failed");
}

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
