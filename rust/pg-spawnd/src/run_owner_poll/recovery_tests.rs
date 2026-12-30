use super::*;
use pg_worker_core::run::chain_record::{self, Admission, Common, Item, Receipt};
use serde_json::Map;
use std::{fs, process::Command};

#[path = "review_tests.rs"]
mod review;

const OWNER: &str = "fixture-owner";
const OTHER: &str = "fixture-other";
const RUN: &str = "run-fixture";

/// Publish a real lifecycle row and a writer-owned step in a disposable owner state.
fn publish_owner(state: &Path, host: &str, run: &str, generation: u64) -> Receipt<Admission> {
    lifecycle::publish(
        state,
        &record_path(state, run),
        &record(host, run, generation),
    )
    .unwrap();
    let receipt = Receipt {
        common: Common {
            schema: 1,
            batch_id: "fixture".into(),
            writer_run_id: run.into(),
            repository: "demo/repo".into(),
            time: chrono::DateTime::from_timestamp(1, 0).unwrap(),
            attempt: 1,
            items: vec![Item {
                key: "demo:ONE".into(),
                revision: "r1".into(),
            }],
            state: "admitted".into(),
            reason: None,
        },
        detail: Admission {
            claimant: "fixture".into(),
            epochs: [("demo:ONE".into(), 1)].into(),
            launch_claimed: None,
            run_bound: false,
            implicit_launch: None,
            computer: host.into(),
            branch: "refs/heads/lane/fixture".into(),
            base_commit: "1".repeat(40),
            reserved_head: None,
        },
    };
    chain_record::write(state, &receipt).unwrap();
    receipt
}

/// Construct the identity carried by the writer and its admitted origin.
fn record(host: &str, run: &str, generation: u64) -> Value {
    json!({"run_id":run,"host":host,"role":"implement","status":"running",
        "run_kind":"native-codex","generation":generation,"started":generation})
}

/// Locate the existing run record inside a disposable state.
fn record_path(state: &Path, run: &str) -> PathBuf {
    state.join("runs").join(run).join("record.json")
}

/// Publish a synthetic admitted origin through the ordinary registration storage helper.
fn register(state: &Path, host: &str, run: &str, generation: u64) {
    register_origin(state, run, record(host, run, generation));
}

/// Save the admitted origin without assuming that the native receipt has a generation.
fn register_origin(state: &Path, run: &str, mut origin: Value) {
    origin["origin_receipt"] = json!(true);
    let path = record_path(state, run);
    crate::records::save_initial_receipt(state, path.parent().unwrap(), &origin, QUERY_BUDGET)
        .unwrap();
}

/// Drive one daemon collection, replacing only the route adapter with real local journal pages.
fn poll(
    state: &Path,
    sources: &[(&str, &Path)],
    mut observe: impl FnMut(&BTreeMap<String, u64>),
) -> View {
    poll_with_settlement(
        state,
        sources,
        |cursors, _| {
            observe(cursors);
            Ok(())
        },
        |_, _| {},
    )
}

/// Inject transport outcomes without replacing collection, settlement or journal reads.
fn poll_with_settlement(
    state: &Path,
    sources: &[(&str, &Path)],
    mut before_query: impl FnMut(&BTreeMap<String, u64>, Duration) -> Result<(), String>,
    settle: impl FnOnce(&View, Duration),
) -> View {
    let directory = state.join("run-lifecycle");
    ensure_private_dir(&directory).unwrap();
    let _guard = lock(&directory).unwrap().unwrap();
    collect_with_query(
        state,
        &directory,
        QUERY_BUDGET,
        true,
        settle,
        |cursors, budget| {
            before_query(cursors, budget)?;
            Ok(sources
                .iter()
                .map(|(host, source)| {
                    let cursor = cursors.get(*host).copied().unwrap_or_default();
                    ((*host).into(), lifecycle::page(source, cursor).unwrap())
                })
                .collect::<Map<_, _>>())
        },
    )
}

/// Publish enough journal entries to exercise the second page without chain steps.
fn fill_history(state: &Path, host: &str) {
    let run = "run-filler";
    let path = record_path(state, run);
    for generation in 1..=100 {
        lifecycle::publish(state, &path, &record(host, run, generation)).unwrap();
    }
}

#[test]
/// A quiet owner can supply the missed step after a disk reload and late registration.
fn quiet_owner_recovers_after_registration_and_restart() {
    let owner = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let controller = tempfile::tempdir().unwrap();
    let state = controller.path();
    let expected = publish_owner(owner.path(), OWNER, RUN, 1);
    publish_owner(owner.path(), OWNER, "run-absent", 1);
    let peer = publish_owner(other.path(), OTHER, "run-peer", 1);
    register(state, OTHER, "run-peer", 1);
    let sources = [(OWNER, owner.path()), (OTHER, other.path())];
    let before = poll(state, &sources, |_| {});
    let cursor = before.snapshot.hosts[OWNER].cursor;
    assert_eq!(cursor, 4);
    assert!(before.current.contains(OWNER));
    assert!(before.current.contains(OTHER));
    assert_eq!(
        chain_record::read::<Admission>(state, "run-peer").unwrap(),
        Some(peer)
    );
    assert!(!record_path(state, RUN).parent().unwrap().exists());

    drop(before);
    register(state, OWNER, RUN, 1);
    let mut asked = Vec::new();
    let after = poll(state, &sources, |cursors| asked.push(cursors.clone()));
    assert_eq!(asked[0][OWNER], cursor);
    assert_eq!(
        lifecycle::page(owner.path(), cursor).unwrap()["rows"],
        json!([])
    );
    assert_eq!(after.snapshot.hosts[OWNER].cursor, cursor);
    assert_eq!(
        chain_record::read::<Admission>(state, RUN).unwrap(),
        Some(expected)
    );
    assert!(after.current.contains(OWNER));
    assert!(!record_path(state, "run-absent").parent().unwrap().exists());
}

#[test]
/// A corrupt origin keeps its host retryable while a peer continues importing.
fn corrupt_origin_blocks_only_its_host() {
    let owner = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let controller = tempfile::tempdir().unwrap();
    let state = controller.path();
    let expected = publish_owner(owner.path(), OWNER, RUN, 1);
    let sources = [(OWNER, owner.path()), (OTHER, other.path())];
    let cursor = poll(state, &sources, |_| {}).snapshot.hosts[OWNER].cursor;
    let path = record_path(state, RUN);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"{").unwrap();
    let mut update = record(OWNER, RUN, 1);
    update["reason"] = json!("fixture progress");
    lifecycle::publish(owner.path(), &record_path(owner.path(), RUN), &update).unwrap();
    assert_eq!(
        lifecycle::page(owner.path(), cursor).unwrap()["next_cursor"],
        cursor + 1
    );
    let peer = publish_owner(other.path(), OTHER, "run-peer", 1);
    register(state, OTHER, "run-peer", 1);
    let view = poll(state, &sources, |_| {});
    assert_eq!(view.snapshot.hosts[OWNER].cursor, cursor);
    assert!(!view.current.contains(OWNER));
    assert!(view.current.contains(OTHER));
    assert_eq!(fs::read(&path).unwrap(), b"{");
    assert_eq!(chain_record::read::<Admission>(state, RUN).unwrap(), None);
    assert_eq!(
        chain_record::read::<Admission>(state, "run-peer").unwrap(),
        Some(peer)
    );

    fs::remove_file(path).unwrap();
    register(state, OWNER, RUN, 1);
    let view = poll(state, &sources, |_| {});
    assert_eq!(view.snapshot.hosts[OWNER].cursor, cursor + 1);
    assert_eq!(
        chain_record::read::<Admission>(state, RUN).unwrap(),
        Some(expected)
    );
}

#[test]
/// Late registration cannot lend authority to pages for a different generation or owner.
fn deferred_pages_recheck_generation_and_owner() {
    const CHILD: &str = "PG_TEST_CHAIN_REPLAY_BINDING";
    if std::env::var_os(CHILD).is_none() {
        let fixture = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
            .env(CHILD, "1")
            .env("XDG_CONFIG_HOME", fixture.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    }
    let owner = tempfile::tempdir().unwrap();
    let controller = tempfile::tempdir().unwrap();
    let state = controller.path();
    for run in [RUN, "run-newer", "run-foreign"] {
        publish_owner(owner.path(), OWNER, run, 1);
    }
    lifecycle::publish(
        owner.path(),
        &record_path(owner.path(), "run-newer"),
        &record(OWNER, "run-newer", 2),
    )
    .unwrap();
    let sources = [(OWNER, owner.path())];
    let cursor = poll(state, &sources, |_| {}).snapshot.hosts[OWNER].cursor;
    register(state, OWNER, RUN, 2);
    register(state, OWNER, "run-newer", 1);
    register(state, OTHER, "run-foreign", 1);
    let view = poll(state, &sources, |_| {});
    assert_eq!(view.snapshot.hosts[OWNER].cursor, cursor);
    assert!(view.current.contains(OWNER));
    for run in [RUN, "run-newer", "run-foreign"] {
        assert_eq!(chain_record::read::<Admission>(state, run).unwrap(), None);
    }
    lifecycle::publish(
        owner.path(),
        &record_path(owner.path(), "run-newer"),
        &record(OWNER, "run-newer", 1),
    )
    .unwrap();
    let view = poll(state, &sources, |_| {});
    assert_eq!(view.snapshot.hosts[OWNER].cursor, cursor + 1);
    assert_eq!(
        chain_record::read::<Admission>(state, "run-newer").unwrap(),
        None
    );
}

#[test]
/// A replay can cross page boundaries without storing the rows or waiting for an early run.
fn replay_window_is_bounded_and_reaches_later_registrations() {
    let owner = tempfile::tempdir().unwrap();
    let controller = tempfile::tempdir().unwrap();
    let state = controller.path();
    publish_owner(owner.path(), OWNER, RUN, 1);
    fill_history(owner.path(), OWNER);
    let later = "run-later";
    let expected = publish_owner(owner.path(), OWNER, later, 1);
    let sources = [(OWNER, owner.path())];
    let view = poll(state, &sources, |_| {});
    assert_eq!(view.snapshot.hosts[OWNER].cursor, 104);
    register(state, OWNER, later, 1);
    poll(state, &sources, |_| {});
    let projection: Value = serde_json::from_slice(
        &fs::read(state.join("run-lifecycle").join(DAEMON_PROJECTION)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        projection["chain_replay"],
        json!({(OWNER): {"cursor": 100, "through": 104, "missed": 1}})
    );
    assert_eq!(chain_record::read::<Admission>(state, later).unwrap(), None);
    let view = poll(state, &sources, |_| {});
    assert_eq!(view.snapshot.hosts[OWNER].cursor, 104);
    assert_eq!(
        chain_record::read::<Admission>(state, later).unwrap(),
        Some(expected)
    );
    assert!(!record_path(state, RUN).parent().unwrap().exists());
}
