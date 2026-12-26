use super::*;
use crate::oversight::clock::FakeClock;
use crate::oversight::collect_tests::fire;
use crate::oversight::config::{Config, BUILTIN, RUNNER_PERIOD};
use crate::oversight::finding::{Remind, Severity, Signal};
use crate::oversight::inbox::Reading;
use crate::oversight::probe_fake::FakeProbe;
use crate::oversight::runner::{run_checks, Runtime};

/// A fake client that drains its spool before its own message, as the real one does: a message
/// to `a-stalled` hangs it, `away` is only queued, `bare` gets no sequence. It notes every
/// message it takes in `taken`.
#[cfg(unix)]
fn fake_client(home: &std::path::Path) {
    fixture_resolver(home, "#!/bin/sh\necho \"$1\"\n");
    let bin = home.join("code/plangraph/tools");
    std::fs::create_dir_all(&bin).unwrap();
    let script = format!(
        "#!/bin/sh\nshift\nif [ \"$1\" = --msg-id ]; then id=$2; to=$4; else id=1f; to=$1; fi\n\
         if grep -qs a-stalled \"$FLEET_MSG_SPOOL\"/*.json; then exec sleep 30; fi\n\
         case \"$to\" in\n\
         a-stalled) echo '{{\"msg_id\":\"new\",\"to\":\"a-stalled\",\"text\":\"n\"}}' > \"$FLEET_MSG_SPOOL/new.json\"; exec sleep 30 ;;\n\
         away) echo 'queued 1f (will retry)' ;;\n\
         bare) echo \"sent $id seq=None\" ;;\n\
         *) echo \"$to $id\" >> {home}/taken; echo \"sent $id seq=7\" ;;\n\
         esac\n",
        home = home.display()
    );
    pg_worker_core::executable_test_support::write_private_executable(
        bin.join("fleet-msg"),
        &script,
    );
}

/// Where the checkout of the fixture home holds the client.
#[cfg(unix)]
fn client_of(home: &std::path::Path) -> std::path::PathBuf {
    home.join("code/plangraph/tools/fleet-msg")
}

#[cfg(unix)]
fn runtime(home: &std::path::Path) -> Runtime {
    Runtime {
        env: Default::default(),
        home: home.into(),
        host: "fixture".into(),
        roles: Default::default(),
        config: Config::parse(BUILTIN).unwrap(),
        probe: std::sync::Arc::new(FakeProbe::default()),
    }
}

/// One delivery from the fixture home.
#[cfg(unix)]
fn sent(
    store: &Store,
    home: &std::path::Path,
    spool: &std::path::Path,
    urgent: &[Finding],
    end: Instant,
) -> Result<Option<Vec<String>>, String> {
    delivery(store, &runtime(home), 1, spool, urgent, end, &mut |_| ())
}

/// The messages the fake client took.
#[cfg(unix)]
fn taken(home: &std::path::Path) -> String {
    std::fs::read_to_string(home.join("taken")).unwrap_or_default()
}

/// Queue one message in a spool as the client writes it.
#[cfg(unix)]
fn queue(folder: &std::path::Path, id: &str, to: &str) {
    std::fs::create_dir_all(folder).unwrap();
    let entry = serde_json::json!({"msg_id":id,"to":to,"text":"URGENT queued","created":1});
    std::fs::write(folder.join(format!("{id}.json")), entry.to_string()).unwrap();
}

/// A line without a numeric receipt is not delivered, only "queued" is called queued, a
/// recipient that hangs takes no time from the others, and past the end nothing starts.
#[cfg(unix)]
#[test]
fn each_recipient_has_its_own_time_and_only_a_receipt_counts() {
    let home = tempfile::tempdir().unwrap();
    fake_client(home.path());
    let spool = home.path().join("spool");
    let client = client_of(home.path());
    let end = Instant::now() + Duration::from_secs(75);
    let env = BTreeMap::new();
    let mut send = bus(&client, &spool, &env, end);
    assert!(send("a-stalled", "line").is_err());
    assert!(!spool.join("new.json").exists());
    let queued = send("away", "line").unwrap_err();
    assert_eq!(queued, "fleet-msg queued the line, not sent");
    assert_eq!(send("bare", "line").unwrap_err(), "delivery not confirmed");
    assert_eq!(send("quick", "line"), Ok(()));
    let mut late = bus(&client, &spool, &env, Instant::now());
    assert!(late("quick", "line").unwrap_err().contains("no time left"));
    assert_eq!(taken(home.path()), "quick 1f\n");
}

/// A recipient with time of its own left starts nothing once the end of the run has passed.
#[cfg(unix)]
#[test]
fn no_command_starts_after_the_end_of_the_run() {
    let home = tempfile::tempdir().unwrap();
    fake_client(home.path());
    let spool = home.path().join("spool");
    let client = client_of(home.path());
    let env = BTreeMap::new();
    let mut send = bus(
        &client,
        &spool,
        &env,
        Instant::now() + Duration::from_secs(2),
    );
    let late = send("overseer", "line").unwrap_err();
    assert!(late.contains("no time left"), "{late}");
    assert!(taken(home.path()).is_empty());
}

/// An old message to a stalled recipient in the shared spool keeps no other line out, and the inbox
/// keeps the failed line due.
#[cfg(unix)]
#[test]
fn an_old_message_to_a_stalled_recipient_holds_back_no_other() {
    let home = tempfile::tempdir().unwrap();
    fake_client(home.path());
    let spool = home.path().join("spool");
    queue(&spool, "old", "a-stalled");
    let store = Store::new(&home.path().join("state"));
    let mut urgent = fire(&store, 1, Severity::Urgent);
    urgent[0].to = ["a-stalled", "b-healthy"].map(str::to_owned).to_vec();
    let end = Instant::now() + Duration::from_secs(30);
    let failed = sent(&store, home.path(), &spool, &urgent, end).unwrap();
    assert_eq!(failed, Some(Vec::new()));
    assert!(taken(home.path()).starts_with("b-healthy 1f\n"));
    assert!(spool.join("old.json").exists() && !spool.join("new.json").exists());
    assert_eq!(store.read().unwrap().still_owed("fixture", &[]).len(), 1);
    assert!(!spool.join("oversight/new.json").exists());
}

/// Two runs never send at once: the second leaves its lines due, also a one-time alert, which
/// goes out at the next run and is quiet once that send is recorded.
#[cfg(unix)]
#[test]
fn a_run_that_finds_the_delivery_taken_leaves_every_line_due() {
    let home = tempfile::tempdir().unwrap();
    fake_client(home.path());
    let spool = home.path().join("spool");
    let store = Store::new(&home.path().join("state"));
    let end = || Instant::now() + Duration::from_secs(30);
    let urgent = fire(&store, 1, Severity::Urgent);
    let other = crate::atomic::lock(&store.root.join("delivery")).unwrap();
    let skipped = sent(&store, home.path(), &spool, &urgent, end()).unwrap();
    assert_eq!(skipped, None);
    assert_eq!(taken(home.path()), "");
    drop(other);
    let urgent = fire(&store, 2, Severity::Urgent);
    assert_eq!(urgent.len(), 1);
    sent(&store, home.path(), &spool, &urgent, end()).unwrap();
    assert_eq!(taken(home.path()), "overseer 1f\n");
    assert!(fire(&store, 3, Severity::Urgent).is_empty());
}

/// A run killed after the old client wrote its entry must leave only the inbox copy. A message
/// separately queued for an unreachable recipient stays under its original ID.
#[cfg(unix)]
#[test]
fn the_next_run_discards_staging_copies_and_preserves_the_shared_queue() {
    let home = tempfile::tempdir().unwrap();
    fake_client(home.path());
    let spool = home.path().join("spool");
    let staging = spool.join("oversight");
    queue(&staging, "left", "quick");
    queue(&staging.join("attempt-killed"), "nested", "quick");
    queue(&spool, "listed", "quick");
    std::fs::write(staging.join("queued.list"), "listed.json\n").unwrap();
    queue(&spool, "kept", "away");
    let store = Store::new(&home.path().join("state"));
    fire(&store, 1, Severity::Urgent);
    let kept = std::fs::read(spool.join("kept.json")).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    let waiting = store.read().unwrap().still_owed("fixture", &[]);
    sent(&store, home.path(), &spool, &waiting, end).unwrap();
    assert_eq!(taken(home.path()), "overseer 1f\n");
    assert!(store.read().unwrap().still_owed("fixture", &[]).is_empty());
    for discarded in [
        "listed.json",
        "oversight/left.json",
        "oversight/queued.list",
        "oversight/attempt-killed",
    ] {
        assert!(!spool.join(discarded).exists(), "{discarded}");
    }
    assert_eq!(std::fs::read(spool.join("kept.json")).unwrap(), kept);
}

/// A link in place of the staging folder is not entered: nothing behind it is moved or deleted
/// and nothing is sent.
#[cfg(unix)]
#[test]
fn a_linked_staging_folder_is_left_alone() {
    let home = tempfile::tempdir().unwrap();
    fake_client(home.path());
    let spool = home.path().join("spool");
    let foreign = home.path().join("foreign");
    queue(&spool, "kept", "quick");
    queue(&foreign, "other", "quick");
    std::os::unix::fs::symlink(&foreign, spool.join("oversight")).unwrap();
    let store = Store::new(&home.path().join("state"));
    let urgent = fire(&store, 1, Severity::Urgent);
    let end = Instant::now() + Duration::from_secs(30);
    sent(&store, home.path(), &spool, &urgent, end).unwrap();
    let client = client_of(home.path());
    let env = BTreeMap::new();
    let mut send = bus(&client, &spool, &env, end);
    let refused = send("overseer", "line").unwrap_err();
    assert_eq!(refused, "the staging folder is not a directory");
    assert!(spool.join("kept.json").exists() && foreign.join("other.json").exists());
    assert!(!spool.join("other.json").exists());
    assert_eq!(taken(home.path()), "");
}

/// A receipt that cannot be written stops no later recipient, is filed as a finding of the run
/// and leaves its line due.
#[test]
fn a_failed_receipt_write_is_filed_and_the_next_recipient_is_still_tried() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let urgent = two_reminders(&store);
    let mut held = None;
    let mut tried = Vec::new();
    let mut log = |_: &str| ();
    let send = |role: &str, _: &str| {
        tried.push(role.to_owned());
        held = (role == "a-first").then(|| crate::atomic::lock(&store.root.join("inbox")).unwrap());
        Ok(())
    };
    let unrecorded = deliver(&store, &urgent, 1, send, &mut log);
    drop(held);
    assert_eq!(tried, ["a-first", "b-second"]);
    assert_eq!(unrecorded.len(), 1, "{unrecorded:?}");
    let inbox = store.read().unwrap();
    assert!(inbox.list("a-first", 1)[0].told.is_none());
    assert!(inbox.list("b-second", 1)[0].told.is_some());
    let runtime = Runtime {
        env: Default::default(),
        home: dir.path().into(),
        host: "fixture".into(),
        roles: Default::default(),
        config: Config::parse(BUILTIN).unwrap(),
        probe: std::sync::Arc::new(FakeProbe::default()),
    };
    record_unrecorded(&store, &runtime, 1, &unrecorded).unwrap();
    let filed = store.read().unwrap();
    let row = filed.list("overseer", 1)[0];
    assert_eq!(row.key, "oversight.blind:delivery:fixture");
}

/// Two reminding findings, one for each of two recipients, not yet handed over.
fn two_reminders(store: &Store) -> Vec<Finding> {
    store
        .edit(|inbox| {
            let mut urgent = Vec::new();
            for role in ["a-first", "b-second"] {
                let mut signal = Signal::new(role, Severity::Urgent, "failed");
                signal.remind = Some(Remind::Full);
                let reading = Reading {
                    host: "fixture",
                    check: role,
                    probe: None,
                    dedup: "<check>",
                    to: &[role.to_owned()],
                    now: 1,
                    period: 300,
                    clear_after: 3,
                };
                urgent.extend(inbox.observe(&reading, vec![signal]).urgent);
            }
            inbox.owe(&urgent);
            Ok(urgent)
        })
        .unwrap()
}

/// Each reminder is recorded as soon as its recipient has it, not when the last send is over.
#[test]
fn a_receipt_is_stored_before_the_next_recipient_is_tried() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let urgent = two_reminders(&store);
    let mut seen = Vec::new();
    let send = |role: &str, _: &str| {
        let inbox = store.read().unwrap();
        seen.push((role.to_owned(), inbox.list("a-first", 1)[0].told.is_some()));
        Ok(())
    };
    deliver(&store, &urgent, 1, send, &mut |_| ());
    let order = [("a-first", false), ("b-second", true)];
    assert_eq!(seen, order.map(|(role, told)| (role.to_owned(), told)));
}

/// The finding about a failed delivery is urgent once it comes back: the next run sends it.
#[test]
fn a_returning_delivery_failure_is_sent_by_the_next_run() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let runtime = std::sync::Arc::new(Runtime {
        env: Default::default(),
        home: dir.path().into(),
        host: "fixture".into(),
        roles: Default::default(),
        config: Config::parse(BUILTIN).unwrap(),
        probe: std::sync::Arc::new(FakeProbe::default()),
    });
    let failed = ["a-first: inbox lock is held".to_owned()];
    record_unrecorded(&store, &runtime, 1, &failed).unwrap();
    for now in 2..=4 {
        record_unrecorded(&store, &runtime, now, &[]).unwrap();
    }
    record_unrecorded(&store, &runtime, 5, &failed).unwrap();
    let report = run_checks(
        &FakeClock(6),
        std::sync::Arc::clone(&runtime),
        &store,
        Some("oversight.stale"),
        Duration::from_secs(5),
    )
    .unwrap();
    let mut due = report.urgent.iter().map(|line| line.key.as_str());
    assert!(due.any(|key| key == "oversight.blind:delivery:fixture"));
}

/// The finding about findings over the limit turns urgent when it stays open: that run sends it.
#[test]
fn a_lasting_flood_finding_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let run = |now, prefix: &str, count: usize| {
        let rows: Vec<_> = (0..count)
            .map(|n| serde_json::json!({"kind":"stall_no_event","key":format!("p:{prefix}{n}")}))
            .collect();
        let mut probe = FakeProbe::default();
        let alarms = serde_json::json!({ "alarms": rows }).to_string();
        probe.http.insert("v1/alarms".into(), alarms.into_bytes());
        let runtime = Runtime {
            env: Default::default(),
            home: dir.path().into(),
            host: "fixture".into(),
            roles: std::collections::BTreeSet::from(["keeper".into()]),
            config: Config::parse(BUILTIN).unwrap(),
            probe: std::sync::Arc::new(probe),
        };
        let limit = Duration::from_secs(5);
        let check = Some("keeper.waiting");
        run_checks(
            &FakeClock(now),
            std::sync::Arc::new(runtime),
            &store,
            check,
            limit,
        )
        .unwrap()
    };
    assert!(run(1, "a", 25).dropped > 0);
    let report = run(1 + 36 * RUNNER_PERIOD, "b", 25);
    let mut due = report.urgent.iter().map(|line| line.check.as_str());
    assert!(due.any(|check| check == "oversight.flood"));
}

#[cfg(unix)]
#[path = "send_session_tests.rs"]
mod session;
