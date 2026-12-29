use super::*;
use crate::session::restart::lifecycle::{read_json, sha256_of, write_json};
use std::{cell::Cell, path::PathBuf};

/// Evidence and events for the older peer of a ready session.
#[derive(Default)]
pub(super) struct Fixture {
    attended_age: Option<u64>,
    peer_guard: Option<PathBuf>,
    pub(super) next_roster_peer: RefCell<Option<Value>>,
    idle: Cell<Option<f64>>,
    idle_during_inbox: Option<f64>,
    pub(super) notices: RefCell<Vec<String>>,
}

impl Fixture {
    /// Read the recorded attendance window through the production parser.
    pub(super) fn peer_window(&self, id: &str) -> Option<u64> {
        let path = self.peer_guard.as_ref()?.join(format!("{id}.json"));
        crate::session::policy::recorded_attendance_window(&path)
    }

    /// Apply the caller's attendance window to the older peer's lease.
    pub(super) fn attended(&self, id: &str, window: u64) -> bool {
        id == NEW1 && self.attended_age.is_some_and(|age| age < window)
    }

    /// Return the older peer's newest transcript age.
    pub(super) fn idle_s(&self, id: &str) -> Option<f64> {
        if id != NEW1 {
            return None;
        }
        self.idle.get()
    }

    /// Apply any transcript update that occurs during the inbox check.
    pub(super) fn check_inbox(&self) {
        if let Some(age) = self.idle_during_inbox {
            self.idle.set(Some(age));
        }
    }
}

/// Run either successor entry point with a verified handoff and an otherwise eligible peer.
fn ready_with_idle_peer(
    peer: Value,
    configure: impl FnOnce(&mut Fake, &Ctx),
    run: impl FnOnce(&dyn Host, &Ctx, &Path) -> Outcome,
) -> (Outcome, Fake) {
    let dir = tempfile::tempdir().unwrap();
    let marker = setup(dir.path());
    let ctx = ctx(dir.path());
    let card = dir.path().join("work/h.card.md");
    fs::write(&card, "# fixture card\n").unwrap();
    let mut ready = read_json(&marker).unwrap();
    ready["card"] = json!(card);
    ready["card_sha256"] = json!(sha256_of(&card));
    write_json(&marker, &ready).unwrap();
    let mut host = Fake::new(
        vec![peer, row(OLD, "routing-0002", Some("working"), 2000)],
        vec![NEW2],
        vec![],
    );
    host.ready.idle.set(Some(1801.0));
    host.ready.peer_guard = Some(dir.path().join("guard-sessions"));
    record_peer_window(&host, 1800);
    configure(&mut host, &ctx);
    let out = run(&host, &ctx, &marker);
    (out, host)
}

fn idle_peer() -> Value {
    row(NEW1, "routing-0001", None, 1000)
}

#[test]
fn ready_starts_beside_an_idle_older_local_peer_and_leaves_it_running() {
    let (out, host) = ready_with_idle_peer(idle_peer(), |_, _| {}, successor::run_ready);
    assert_eq!(out, Outcome::Started(NEW2.to_owned()));
    assert_eq!(host.launches(), 1);
    assert!(host.live(&host.rows.borrow()[0]));
    assert!(!host.calls.borrow().iter().any(|c| c.ends_with(&NEW1[..8])));
    assert!(host
        .ready
        .notices
        .borrow()
        .iter()
        .any(|line| line.contains(NEW1)));
}

/// The watchdog's successor entry point still refuses the same older peer.
#[test]
fn watchdog_successor_refuses_an_older_idle_local_peer() {
    let (out, host) = ready_with_idle_peer(idle_peer(), |_, _| {}, successor::run);
    assert!(matches!(out, Outcome::Skipped(why) if why.contains(NEW1)));
    assert_eq!(host.launches(), 0);
}

fn assert_peer_blocks(peer: Value, configure: impl FnOnce(&mut Fake, &Ctx)) {
    let (out, host) = ready_with_idle_peer(peer, configure, successor::run_ready);
    assert!(matches!(out, Outcome::Skipped(why) if why.contains(NEW1)));
    assert_eq!(host.launches(), 0);
}

#[test]
fn an_edited_ready_card_cannot_admit_an_idle_peer() {
    assert_peer_blocks(idle_peer(), |_, ctx| {
        fs::write(ctx.state.with_file_name("work").join("h.card.md"), "edited").unwrap();
    });
}

#[test]
fn a_working_peer_blocks_ready_even_with_an_old_transcript() {
    assert_peer_blocks(row(NEW1, "routing-0001", Some("working"), 1000), |_, _| {});
}

#[test]
fn an_attended_peer_blocks_ready() {
    assert_peer_blocks(idle_peer(), |host, _| host.attended.push(NEW1));
}

#[test]
fn a_newer_peer_blocks_ready() {
    assert_peer_blocks(row(NEW1, "routing-0003", None, 3000), |_, _| {});
}

#[test]
fn a_remote_peer_in_the_roster_blocks_ready() {
    let mut peer = idle_peer();
    peer["host"] = json!("elsewhere");
    assert_peer_blocks(peer, |_, _| {});
}

#[test]
fn a_peer_of_unknown_age_blocks_ready() {
    assert_peer_blocks(row(NEW1, "routing", None, 0), |_, _| {});
}

#[test]
fn the_peer_named_by_the_launch_record_blocks_ready() {
    assert_peer_blocks(idle_peer(), |_, ctx| {
        let path = ctx.state.join("launch/routing.json");
        let mut spec = read_json(&path).unwrap();
        spec["session_id"] = json!(NEW1);
        write_json(&path, &spec).unwrap();
    });
}

/// The peer's 60-minute lease still counts after 40 minutes.
#[test]
fn the_peers_own_attendance_window_blocks_ready() {
    assert_peer_blocks(idle_peer(), |host, _| {
        record_peer_window(host, 3600);
        host.ready.idle.set(Some(2400.0));
        host.ready.attended_age = Some(2400);
    });
}

/// A missing or unreadable recorded window leaves attendance unverified.
#[test]
fn an_unknown_peer_attendance_window_blocks_ready() {
    assert_peer_blocks(idle_peer(), |host, _| {
        let path = host
            .ready
            .peer_guard
            .as_ref()
            .unwrap()
            .join(format!("{NEW1}.json"));
        fs::write(path, "{unreadable").unwrap();
    });
}

/// A launcher that won the lock first takes precedence over the inbox refusal.
#[test]
fn a_peer_that_started_before_the_locked_read_preserves_the_retry() {
    let (out, host) = ready_with_idle_peer(
        idle_peer(),
        |host, _| {
            *host.ready.next_roster_peer.borrow_mut() =
                Some(row(NEW2, "routing-0003", Some("working"), 3000));
            host.handoff_refusal = Some("inbox refusal");
        },
        successor::run_ready,
    );
    assert!(matches!(out, Outcome::Skipped(why) if why.contains(NEW2)));
    assert!(host.alerts.borrow().is_empty());
}

/// A peer that writes to its transcript while the inbox is checked holds the launch.
#[test]
fn a_peer_that_resumes_during_the_inbox_check_blocks_ready() {
    assert_peer_blocks(idle_peer(), |host, _| {
        host.ready.idle_during_inbox = Some(1.0)
    });
}

/// Write the fixture's launch-recorded attendance window for the older peer.
fn record_peer_window(host: &Fake, seconds: u64) {
    let path = host
        .ready
        .peer_guard
        .as_ref()
        .unwrap()
        .join(format!("{NEW1}.json"));
    write_json(&path, &json!({"attended_window_s": seconds})).unwrap();
}

#[test]
fn an_older_live_session_without_proven_idle_time_blocks_the_successor() {
    assert_peer_blocks(idle_peer(), |host, _| host.ready.idle.set(None));
    assert_peer_blocks(idle_peer(), |host, _| host.ready.idle.set(Some(1.0)));
}

/// A refused handoff leaves the session live and permits a retry after acknowledgment.
#[test]
fn ready_refuses_unacknowledged_friction_before_launching() {
    let dir = tempfile::tempdir().unwrap();
    let marker = setup(dir.path());
    let ctx = ctx(dir.path());
    let mut host = Fake::new(
        vec![row(OLD, "routing-0001", Some("working"), 1)],
        vec![NEW1],
        vec![],
    );
    host.handoff_refusal = Some("unacknowledged friction fixture");
    assert!(
        matches!(successor::run_ready(&host, &ctx, &marker), Outcome::Failed(reason)
        if reason.contains("unacknowledged friction fixture"))
    );
    assert_eq!(host.launches(), 0);
    assert_eq!(host.rows.borrow()[0]["state"], "working");
    host.handoff_refusal = None;
    assert_eq!(
        successor::run_ready(&host, &ctx, &marker),
        Outcome::Started(NEW1.into())
    );
}
