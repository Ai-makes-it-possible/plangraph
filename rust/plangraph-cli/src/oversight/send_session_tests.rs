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
    let end = || Instant::now() + Duration::from_secs(20);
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

/// The client receives a private inventory with the resolved session and absolute file paths.
#[cfg(unix)]
#[test]
fn delivery_projects_the_inventory_for_a_resolver_on_path() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    fake_client(home);
    let bin = home.join(".local/bin");
    let other = home.join("other-bin");
    std::fs::create_dir(&other).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        other.join("fleet-name"),
        "#!/bin/sh\n[ \"$1\" = overseer ] && echo lead-0042\n",
    );
    std::fs::remove_file(bin.join("fleet-name")).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        client_of(home),
        r#"#!/bin/sh
set -e
[ "$1 $2" = "send lead-0042" ]
[ "$FLEET_MSG_INVENTORY" != "$FIXTURE_INVENTORY" ]
/bin/grep -q '"lead-0042":"node"' "$FLEET_MSG_INVENTORY"
/bin/grep -q "$HOME/fixture.key" "$FLEET_MSG_INVENTORY"
echo 'sent 1f seq=7'
"#,
    );
    let inventory = home.join("inventory.json");
    let original =
        r#"{"hosts":[{"host":"node","key_file":"fixture.key"}],"agents":{"overseer":"node"}}"#;
    std::fs::write(&inventory, original).unwrap();
    let mut runtime = runtime(home);
    runtime.env = BTreeMap::from([
        (
            "FLEET_MSG_INVENTORY".into(),
            inventory.to_string_lossy().into_owned(),
        ),
        (
            "FIXTURE_INVENTORY".into(),
            inventory.to_string_lossy().into_owned(),
        ),
        ("HOME".into(), home.to_string_lossy().into_owned()),
        ("PATH".into(), other.to_string_lossy().into_owned()),
    ]);
    let store = Store::new(&home.join("state"));
    let urgent = fire(&store, 1, Severity::Urgent);
    delivery(
        &store,
        &runtime,
        1,
        &home.join("spool"),
        &urgent,
        Instant::now() + Duration::from_secs(30),
        &mut |_| {},
    )
    .unwrap();
    assert!(store.read().unwrap().still_owed("fixture", &[]).is_empty());
    assert_eq!(std::fs::read_to_string(inventory).unwrap(), original);
}

/// Damaged legacy bookkeeping cannot block an inbox delivery or release uncertain spool copies.
#[cfg(unix)]
#[test]
fn broken_legacy_cleanup_leaves_the_inbox_deliverable() {
    for damage in ["queued.list", "listed"] {
        let home = tempfile::tempdir().unwrap();
        fake_client(home.path());
        let spool = home.path().join("spool");
        let staging = spool.join(STAGING);
        std::fs::create_dir_all(&staging).unwrap();
        if damage == "queued.list" {
            std::fs::create_dir(staging.join("queued.list")).unwrap();
        } else {
            std::fs::write(staging.join("queued.list"), "listed.json\n").unwrap();
            std::fs::create_dir(spool.join("listed.json")).unwrap();
        }
        queue(&spool, "uncertain", "quick");
        let store = Store::new(&home.path().join("state"));
        let urgent = fire(&store, 1, Severity::Urgent);
        let mut logs = Vec::new();
        delivery(
            &store,
            &runtime(home.path()),
            1,
            &spool,
            &urgent,
            Instant::now() + Duration::from_secs(30),
            &mut |line| logs.push(line.to_owned()),
        )
        .unwrap();
        assert_eq!(taken(home.path()), "overseer 1f\n", "{logs:?}");
        assert!(logs.iter().any(|line| line.starts_with("NOTIFY-CLEANUP")));
        assert!(spool.join("uncertain.json").exists());
    }
}

/// An earlier slow send to the same recipient cannot shorten the next cause's command slot.
#[cfg(unix)]
#[test]
fn every_cause_gets_its_own_full_send_slot() {
    let home = tempfile::tempdir().unwrap();
    fake_client(home.path());
    let client = client_of(home.path());
    pg_worker_core::executable_test_support::write_executable(
        &client,
        "#!/bin/sh\nsleep 4.5\necho 'sent 1f seq=7'\n",
    );
    let spool = home.path().join("spool");
    let env = BTreeMap::new();
    let mut send = bus(
        &client,
        &spool,
        &env,
        Instant::now() + Duration::from_secs(30),
    );
    assert_eq!(send("overseer", "first cause"), Ok(()));
    assert_eq!(send("overseer", "second cause"), Ok(()));
}
