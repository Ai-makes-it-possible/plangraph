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
    assert_eq!(
        *host.handoff_scopes.borrow(),
        [Some((OLD.into(), "routing".into()))]
    );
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
