use super::*;
use pg_worker_core::run::{chain_record::Step, record_io::atomic_write_private};
use std::cell::Cell;

#[test]
/// A replay timeout follows forward pagination and ordinary settlement.
fn replay_timeout_leaves_forward_pagination_and_settlement_first() {
    let owner = tempfile::tempdir().unwrap();
    let peer = tempfile::tempdir().unwrap();
    let controller = tempfile::tempdir().unwrap();
    let state = controller.path();
    let sources = [(OWNER, owner.path()), (OTHER, peer.path())];
    publish_owner(owner.path(), OWNER, RUN, 1);
    poll(state, &sources, |_| {});
    fill_history(owner.path(), OWNER);
    let tail = "run-tail";
    lifecycle::publish(
        owner.path(),
        &record_path(owner.path(), tail),
        &record(OWNER, tail, 1),
    )
    .unwrap();
    let run = "run-peer";
    register(state, OTHER, run, 1);
    let mut terminal = record(OTHER, run, 1);
    terminal["status"] = json!("completed");
    terminal["ended"] = json!(2);
    lifecycle::publish(peer.path(), &record_path(peer.path(), run), &terminal).unwrap();

    let settled = Cell::new(false);
    let replayed = Cell::new(false);
    let view = poll_with_settlement(
        state,
        &sources,
        |cursors, budget| {
            if cursors[OWNER] == 0 {
                assert!(settled.get());
                assert!(budget <= QUERY_BUDGET / 3);
                replayed.set(true);
                return Err("fixture replay timeout".into());
            }
            Ok(())
        },
        |view, budget| {
            assert_eq!(view.snapshot.hosts[OWNER].cursor, 103);
            assert!(view.current.contains(OTHER));
            assert!(!budget.is_zero());
            settle_mirrors(state, view, budget);
            assert_eq!(
                records::read_record_file(&record_path(state, run))
                    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message))["ended"],
                2
            );
            settled.set(true);
        },
    );
    assert!(replayed.get());
    assert!(view.current.contains(OWNER));
    assert!(view.current.contains(OTHER));
}

#[test]
/// A corrupt historical chain destination leaves healthy runs on that host importable.
fn corrupt_history_leaves_same_host_current_and_other_runs_importable() {
    let owner = tempfile::tempdir().unwrap();
    let controller = tempfile::tempdir().unwrap();
    let state = controller.path();
    let sources = [(OWNER, owner.path())];
    let expected = publish_owner(owner.path(), OWNER, RUN, 1);
    let historical = publish_owner(owner.path(), OWNER, "run-historical", 1);
    poll(state, &sources, |_| {});
    register(state, OWNER, RUN, 1);
    register(state, OWNER, "run-historical", 1);
    let chain = record_path(state, RUN).with_file_name("chain");
    fs::create_dir(&chain).unwrap();
    let corrupt = chain.join(Admission::FILE);
    fs::write(&corrupt, b"{").unwrap();

    let forward = publish_owner(owner.path(), OWNER, "run-forward", 1);
    register(state, OWNER, "run-forward", 1);
    let view = poll(state, &sources, |_| {});
    assert_eq!(view.snapshot.hosts[OWNER].cursor, 6);
    assert!(view.current.contains(OWNER));
    assert_eq!(fs::read(&corrupt).unwrap(), b"{");
    assert_eq!(
        chain_record::read::<Admission>(state, "run-historical").unwrap(),
        Some(historical)
    );
    assert_eq!(
        chain_record::read::<Admission>(state, "run-forward").unwrap(),
        Some(forward)
    );

    fs::remove_file(corrupt).unwrap();
    poll(state, &sources, |_| {});
    assert_eq!(
        chain_record::read::<Admission>(state, RUN).unwrap(),
        Some(expected)
    );
}

#[test]
/// An owner resume between queries invalidates the old view even for an early replay page.
fn replay_rejects_receipt_changed_after_forward_observation() {
    let owner = tempfile::tempdir().unwrap();
    let controller = tempfile::tempdir().unwrap();
    let state = controller.path();
    let sources = [(OWNER, owner.path())];
    let mut receipt = publish_owner(owner.path(), OWNER, RUN, 1);
    fill_history(owner.path(), OWNER);
    let cursor = poll(state, &sources, |_| {}).snapshot.hosts[OWNER].cursor;
    register(state, OWNER, RUN, 1);
    let mut resumed = false;
    let view = poll(state, &sources, |cursors| {
        if cursors[OWNER] == 0 && !resumed {
            lifecycle::publish(
                owner.path(),
                &record_path(owner.path(), RUN),
                &record(OWNER, RUN, 2),
            )
            .unwrap();
            receipt.common.attempt = 2;
            chain_record::write(owner.path(), &receipt).unwrap();
            resumed = true;
        }
    });
    assert!(resumed);
    assert_eq!(view.snapshot.hosts[OWNER].cursor, cursor);
    assert_eq!(chain_record::read::<Admission>(state, RUN).unwrap(), None);
}

#[test]
/// A pre-upgrade cursor backfills a quiet native receipt registered without a generation.
fn pre_upgrade_checkpoint_recovers_generation_less_origin() {
    let owner = tempfile::tempdir().unwrap();
    let controller = tempfile::tempdir().unwrap();
    let state = controller.path();
    let sources = [(OWNER, owner.path())];
    let expected = publish_owner(owner.path(), OWNER, RUN, 1);
    let mut legacy = record(OWNER, RUN, 1);
    legacy.as_object_mut().unwrap().remove("generation");
    lifecycle::publish(owner.path(), &record_path(owner.path(), RUN), &legacy).unwrap();
    let snapshot = poll(state, &sources, |_| {}).snapshot;
    let cursor = snapshot.hosts[OWNER].cursor;
    let path = state.join("run-lifecycle").join(DAEMON_PROJECTION);
    atomic_write_private(&path, &serde_json::to_vec(&snapshot).unwrap()).unwrap();

    register_origin(state, RUN, legacy);
    let view = poll(state, &sources, |cursors| assert!(cursors[OWNER] <= cursor));
    assert_eq!(view.snapshot.hosts[OWNER].cursor, cursor);
    assert!(view.current.contains(OWNER));
    assert_eq!(
        chain_record::read::<Admission>(state, RUN).unwrap(),
        Some(expected)
    );
}
