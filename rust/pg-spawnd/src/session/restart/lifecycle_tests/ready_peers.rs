use super::*;
use crate::session::restart::lifecycle::{read_json, sha256_of, write_json};

fn ready_with_idle_peer(peer: Value, configure: impl FnOnce(&mut Fake, &Ctx)) -> (Outcome, Fake) {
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
    host.idle.insert(NEW1, 1801.0);
    host.peer_guard = Some(dir.path().join("guard-sessions"));
    record_peer_window(&host, 1800);
    configure(&mut host, &ctx);
    let out = successor::run(&host, &ctx, &marker);
    (out, host)
}

fn idle_peer() -> Value {
    row(NEW1, "routing-0001", None, 1000)
}

#[test]
fn ready_starts_beside_an_idle_older_local_peer_and_leaves_it_running() {
    let (out, host) = ready_with_idle_peer(idle_peer(), |_, _| {});
    assert_eq!(out, Outcome::Started(NEW2.to_owned()));
    assert_eq!(host.launches(), 1);
    assert!(host.live(&host.rows.borrow()[0]));
    assert!(!host.calls.borrow().iter().any(|c| c.ends_with(&NEW1[..8])));
    assert!(host.notices.borrow().iter().any(|line| line.contains(NEW1)));
}

fn assert_peer_blocks(peer: Value, configure: impl FnOnce(&mut Fake, &Ctx)) {
    let (out, host) = ready_with_idle_peer(peer, configure);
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

/// A remote owner blocks ready even when its local peer qualifies for the exemption.
#[test]
fn a_newer_remote_owner_blocks_ready_beside_an_idle_local_peer() {
    let (out, host) = ready_with_idle_peer(idle_peer(), |host, _| {
        host.remote
            .push(row(NEW2, "routing-0003", Some("working"), 3000));
    });
    assert!(matches!(out, Outcome::Skipped(why) if why.contains("routing-0003")));
    assert_eq!(host.launches(), 0);
}

/// A remote peer cannot qualify for the local exemption or erase a watchdog try.
#[test]
fn an_older_remote_peer_refuses_ready_as_a_failed_attempt() {
    let (out, host) = ready_with_idle_peer(idle_peer(), |host, _| {
        host.remote.push(row(NEW2, "routing-0000", None, 500));
    });
    assert!(matches!(out, Outcome::Failed(why) if why.contains("routing-0000")));
    assert_eq!(host.launches(), 0);
}

/// The peer's 60-minute lease still counts after 40 minutes.
#[test]
fn the_peers_own_attendance_window_blocks_ready() {
    assert_peer_blocks(idle_peer(), |host, _| {
        record_peer_window(host, 3600);
        host.idle.insert(NEW1, 2400.0);
        host.attended_age = Some((NEW1, 2400));
    });
}

/// A missing or unreadable recorded window leaves attendance unverified.
#[test]
fn an_unknown_peer_attendance_window_blocks_ready() {
    assert_peer_blocks(idle_peer(), |host, _| {
        let path = host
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
    let (out, host) = ready_with_idle_peer(idle_peer(), |host, _| {
        *host.next_roster_peer.borrow_mut() =
            Some(row(NEW2, "routing-0003", Some("working"), 3000));
        host.handoff_refusal = Some("inbox refusal");
    });
    assert!(matches!(out, Outcome::Skipped(why) if why.contains(NEW2)));
    assert!(host.alerts.borrow().is_empty());
}
/// Write the fixture's launch-recorded attendance window for the older peer.
fn record_peer_window(host: &Fake, seconds: u64) {
    let path = host
        .peer_guard
        .as_ref()
        .unwrap()
        .join(format!("{NEW1}.json"));
    write_json(&path, &json!({"attended_window_s": seconds})).unwrap();
}

#[test]
fn an_older_live_session_without_proven_idle_time_blocks_the_successor() {
    let dir = tempfile::tempdir().unwrap();
    let marker = setup(dir.path());
    let rows = vec![
        row(OLD, "routing-0002", Some("working"), 2000),
        row(NEW1, "routing-0001", None, 1000),
    ];
    let host = Fake::new(rows, vec![NEW2], vec![]);
    let out = successor::run(&host, &ctx(dir.path()), &marker);
    assert!(
        matches!(&out, Outcome::Skipped(why) if why.contains(NEW1)),
        "{out:?}"
    );
    assert_eq!(host.launches(), 0);
}
