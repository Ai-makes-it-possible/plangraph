use super::*;
use crate::session::restart::lifecycle::{read_json, session_id, sha256_of};

/// Attach the outgoing session's timestamped card to a ready fixture.
fn add_ready_card(marker: &Path, session: &str) {
    let card = marker.with_extension("card.md");
    fs::write(&card, format!("# routing card · {session} · 1970-01-01T00:01Z\n## Goal\n- g\n## Keeper\n- none\n## Done\n- none\n## In flight\n- none\n## Planned\n- none\n## Open\n- none\n## Traps\n- none\n## Drill-down\n- none\n")).unwrap();
    let mut ready = read_json(marker).unwrap();
    ready["card_snapshot"] = json!(card);
    ready["card_sha256"] = json!(sha256_of(&card).unwrap());
    ready["ts"] = json!(90.0);
    fs::write(marker, ready.to_string()).unwrap();
}

/// A higher counter or a start after the card both prove a successor already exists.
#[test]
fn a_newer_live_session_of_the_role_means_no_launch() {
    for (outgoing, peer, started) in [
        ("routing-0001", "routing-0002", 2000),
        ("routing-0002", "routing-0001", 61000),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let marker = setup(dir.path());
        add_ready_card(&marker, outgoing);
        let rows = vec![
            row(OLD, outgoing, Some("working"), 1000),
            row(NEW1, peer, None, started),
        ];
        let host = Fake::new(rows, vec![NEW2], vec![]);
        let out = successor::run(&host, &ctx(dir.path()), &marker);
        assert!(
            matches!(&out, Outcome::Skipped(why) if why.contains(NEW1)),
            "{out:?}"
        );
        assert_eq!(host.launches(), 0);
        assert!(host.alerts.borrow().is_empty());
    }
}

/// A checked ready pair starts one successor and leaves the older idle session alone.
#[test]
fn an_older_live_session_of_the_role_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let marker = setup(dir.path());
    add_ready_card(&marker, "routing-0002");
    let rows = vec![
        row(OLD, "routing-0002", Some("working"), 2000),
        row(NEW1, "routing-0001", None, 1000),
    ];
    let host = Fake::new(rows, vec![NEW2], vec![]);
    assert_eq!(
        successor::run(&host, &ctx(dir.path()), &marker),
        Outcome::Started(NEW2.to_owned())
    );
    assert!(matches!(
        successor::run(&host, &ctx(dir.path()), &marker),
        Outcome::Skipped(_)
    ));
    assert_eq!(host.launches(), 1);
    assert!(host
        .roster()
        .unwrap()
        .iter()
        .any(|row| session_id(row) == NEW1 && host.live(row)));
}
