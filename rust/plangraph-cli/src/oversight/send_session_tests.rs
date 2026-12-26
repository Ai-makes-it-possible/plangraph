use super::*;

/// All waiting causes remain due while the resolver has no live session.
#[cfg(unix)]
#[test]
fn absent_overseer_session_leaves_one_finding_for_the_whole_backlog() {
    let home = tempfile::tempdir().unwrap();
    fake_client(home.path());
    let site = home.path().join(".config/plangraph");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(
        site.join("site.toml"),
        "[oversight]\noverseer_role = \"lead\"\n",
    )
    .unwrap();
    fixture_resolver(home.path(), "#!/bin/sh\nexit 1\n");
    let spool = home.path().join("spool");
    let store = Store::new(&home.path().join("state"));
    let end = || Instant::now() + Duration::from_secs(5);
    let initial = fire(&store, 1, Severity::Urgent);
    for _ in 0..2 {
        sent(&store, home.path(), &spool, &initial, end()).unwrap();
    }
    let inbox = store.read().unwrap();
    assert_eq!(inbox.still_owed("fixture", &[]).len(), 1);
    let absent: Vec<_> = inbox
        .list("overseer", 1)
        .into_iter()
        .filter(|row| row.probe.as_deref() == Some("alarm-target") && row.is_open())
        .collect();
    assert_eq!(absent.len(), 1);
    assert!(absent[0].summary.contains("lead"));
    assert_eq!(taken(home.path()), "");

    fixture_resolver(
        home.path(),
        "#!/bin/sh\n[ \"$1\" = lead ] && echo lead-0042\n",
    );
    sent(&store, home.path(), &spool, &initial, end()).unwrap();
    assert_eq!(taken(home.path()), "lead-0042 1f\n");
    assert!(store.read().unwrap().still_owed("fixture", &[]).is_empty());
}
