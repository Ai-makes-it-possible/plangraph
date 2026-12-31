use super::clock::timestamp;
use super::collect::{collect, Target};
use super::config::{fixture_config, OWNER};
use super::finding::{Ack, Finding, State};
use super::inbox::{write_json, Store};
use super::inbox_ack::acknowledge;
use super::inbox_tests::{cause_finding, store_finding};
use super::inbox_view::{inbox_rows, inbox_text, InboxOwnership};

fn authority_fixture_target(id: &str, aliases: &[&str]) -> Target {
    Target {
        id: id.into(),
        aliases: aliases.iter().map(|name| (*name).into()).collect(),
        route: None,
        wsl: None,
    }
}

fn authority_fixture_listing(target: &Target, rows: &[Finding]) -> Result<String, String> {
    Ok(format!(
        "RUNNER OK {} 0s\n{}",
        target.id,
        serde_json::to_string(rows).unwrap()
    ))
}

#[test]
fn inbox_source_authority_keeps_local_alarm_when_remote_copy_clears_it() {
    for (cached_emitter, acknowledged) in
        [(false, false), (false, true), (true, false), (true, true)]
    {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path());
        let row = cause_finding("fixture-emitter", "fixture-alarm", 100, 1, &["overseer"]);
        store_finding(&store.root, &row);
        let mut cleared = row.clone();
        if acknowledged {
            cleared.ack = Some(Ack {
                by: "overseer".into(),
                at: timestamp(180),
                item: "fixture:ACK".into(),
                lesson: None,
                fix_commit: None,
            });
        } else {
            cleared.state = State::Cleared;
            cleared.cleared_at = Some(timestamp(180));
        }
        cleared.touch();
        let id = if cached_emitter {
            "fixture-emitter"
        } else {
            "fixture-mirror"
        };
        let targets = [authority_fixture_target(id, &[])];
        if cached_emitter {
            write_json(
                &store.root.join("collect/overseer/fixture-emitter.json"),
                &[&cleared],
            )
            .unwrap();
        }
        let reports = collect(&store, "overseer", 200, &targets, |target, _| {
            if cached_emitter {
                return Err("fixture emitter unavailable".into());
            }
            authority_fixture_listing(target, std::slice::from_ref(&cleared))
        })
        .unwrap();
        let inbox = store.read().unwrap();
        let local = authority_fixture_target("fixture-collector", &[]);
        let ownership = InboxOwnership::new(None, &local, &targets, &reports);
        let rows = inbox_rows(&inbox, &reports, "overseer", 200);
        let lines = inbox_text(rows, &ownership, 200, true, true);
        assert!(
            lines.iter().any(|line| line.contains(&row.id)),
            "{id}: {lines:?}"
        );
    }
}

#[test]
fn inbox_source_authority_routes_ack_to_emitter_instead_of_mirror_cache() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(&temp.path().join("collector"));
    let emitter = Store::new(&temp.path().join("emitter"));
    let row = cause_finding(
        "fixture-emitter-alias",
        "fixture-alarm",
        100,
        1,
        &["overseer"],
    );
    store_finding(&store.root, &row);
    store_finding(&emitter.root, &row);
    let mut mirror = row.clone();
    mirror.touch();
    let emitter_target = authority_fixture_target("fixture-emitter", &["fixture-emitter-alias"]);
    super::inbox_ack::inspection::save(&store, "overseer", [(&emitter_target, &row)].into_iter())
        .unwrap();
    write_json(
        &store.root.join("collect/overseer/fixture-mirror.json"),
        &[mirror],
    )
    .unwrap();
    acknowledge(
        &store,
        (&authority_fixture_target("fixture-collector", &[]), 200),
        &row.id,
        &[
            ("--item", "fixture:ACK"),
            ("--host", "fixture-emitter"),
            ("--opening", "0:100"),
        ]
        .into(),
        || {
            Ok(vec![
                authority_fixture_target("fixture-mirror", &[]),
                authority_fixture_target("fixture-emitter", &["fixture-emitter-alias"]),
            ])
        },
        |target, _| authority_fixture_listing(target, std::slice::from_ref(&row)),
        |target, role, id, opening, _| {
            assert_eq!(target.id, "fixture-emitter");
            assert_eq!(opening, super::inbox_ack::Opening::from(&row));
            emitter.edit(|inbox| inbox.ack(id, role, 200, Some("fixture:ACK"), None, None))
        },
    )
    .unwrap();
    assert!(emitter
        .read()
        .unwrap()
        .finding(&row.id)
        .unwrap()
        .ack
        .is_some());
    assert!(store
        .read()
        .unwrap()
        .finding(&row.id)
        .unwrap()
        .ack
        .is_none());
}

#[test]
fn inbox_source_authority_refuses_local_ack_when_foreign_emitter_is_unreachable() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(temp.path());
    let row = cause_finding("fixture-emitter", "fixture-alarm", 100, 1, &["overseer"]);
    store_finding(&store.root, &row);
    let local = authority_fixture_target("fixture-collector", &[]);
    let target = || authority_fixture_target("fixture-emitter", &[]);
    std::fs::create_dir_all(target().cache_path(&store, "overseer")).unwrap();
    let mut newer = row.clone();
    newer.count = 5;
    newer.touch();
    let targets = [target()];
    let reports = collect(&store, "overseer", 200, &targets, |target, _| {
        authority_fixture_listing(target, std::slice::from_ref(&newer))
    })
    .unwrap();
    let inbox = store.read().unwrap();
    let ownership = InboxOwnership::new(None, &local, &targets, &reports);
    let lines = inbox_text(
        inbox_rows(&inbox, &reports, "overseer", 200),
        &ownership,
        200,
        true,
        true,
    );
    assert!(lines
        .iter()
        .any(|line| line.contains(&row.id) && line.contains("count=5")));
    super::inbox_ack::inspection::save(&store, "overseer", [(&targets[0], &newer)].into_iter())
        .unwrap();
    let result = acknowledge(
        &store,
        (&local, 200),
        &row.id,
        &[
            ("--item", "fixture:ACK"),
            ("--host", "fixture-emitter"),
            ("--opening", "0:100"),
        ]
        .into(),
        || Ok(vec![target()]),
        |_, _| Err("fixture emitter unavailable".into()),
        |_, _, _, _, _| panic!("no emitter verified the finding"),
    );
    assert!(result.is_err());
    assert!(store
        .read()
        .unwrap()
        .finding(&row.id)
        .unwrap()
        .ack
        .is_none());
}

#[test]
fn inbox_source_authority_applies_fixed_revision_from_live_emitter() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(&temp.path().join("collector"));
    let emitter = Store::new(&temp.path().join("emitter"));
    let row = cause_finding(
        "fixture-emitter-alias",
        "fixture-alarm",
        100,
        1,
        &["overseer"],
    );
    store_finding(&store.root, &row);
    let mut terminal = row.clone();
    terminal.state = State::Cleared;
    terminal.cleared_at = Some(timestamp(180));
    terminal.touch();
    store_finding(&emitter.root, &terminal);
    let local = authority_fixture_target("fixture-collector", &[]);
    let targets = [authority_fixture_target(
        "fixture-emitter",
        &["fixture-emitter-alias"],
    )];
    acknowledge(
        &emitter,
        (&targets[0], 190),
        &row.id,
        &[
            ("--item", "fixture:ACK"),
            ("--fix", "0123456789abcdef0123456789abcdef01234567"),
            ("--host", "fixture-emitter"),
            ("--local-only", ""),
            ("--opening", "0:100"),
        ]
        .into(),
        || panic!("a pinned ack stays on its emitter"),
        |_, _| panic!("a pinned ack needs no lookup"),
        |_, _, _, _, _| panic!("a pinned ack cannot forward"),
    )
    .unwrap();
    let emitted = emitter.read().unwrap();
    assert!(emitted.list("overseer", 200).is_empty());
    let rows: Vec<_> = emitted
        .role_rows("overseer", 200, true)
        .into_iter()
        .cloned()
        .collect();
    assert_eq!(rows.len(), 1);
    let reports = collect(&store, "overseer", 200, &targets, |target, _| {
        authority_fixture_listing(target, &rows)
    })
    .unwrap();
    let inbox = store.read().unwrap();
    let ownership = InboxOwnership::new(None, &local, &targets, &reports);
    let lines = inbox_text(
        inbox_rows(&inbox, &reports, "overseer", 200),
        &ownership,
        200,
        false,
        false,
    );
    assert!(
        !lines.iter().any(|line| line.contains(&row.id)),
        "{lines:?}"
    );
    assert!(inbox.finding(&row.id).unwrap().is_open());
}

#[test]
fn inbox_source_authority_qualifies_colliding_ids_by_emitter() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(&temp.path().join("local"));
    let emitter = Store::new(&temp.path().join("remote"));
    let local = authority_fixture_target("fixture-local", &["fixture-local-alias"]);
    let remote = || authority_fixture_target("fixture-remote", &[]);
    let row = cause_finding("fixture-local-alias", "shared", 100, 1, &["overseer"]);
    let other = cause_finding("fixture-remote", "shared", 100, 1, &["overseer"]);
    assert_eq!(row.id, other.id);
    store_finding(&store.root, &row);
    store_finding(&emitter.root, &other);
    write_json(&remote().cache_path(&store, "overseer"), &[&other]).unwrap();
    super::inbox_ack::inspection::save(&store, "overseer", [(&remote(), &other)].into_iter())
        .unwrap();
    let ack = |host| {
        let mut flags = std::collections::BTreeMap::from([("--item", "fixture:ACK")]);
        if let Some(host) = host {
            flags.insert("--host", host);
            flags.insert("--opening", "0:100");
        }
        acknowledge(
            &store,
            (&local, 200),
            &row.id,
            &flags,
            || Ok(vec![remote()]),
            |_, _| panic!("the fixture already has the remote routing hint"),
            |target, role, id, opening, _| {
                assert_eq!(target.id, "fixture-remote");
                assert_eq!(opening, super::inbox_ack::Opening::from(&other));
                emitter.edit(|inbox| inbox.ack(id, role, 200, Some("fixture:ACK"), None, None))
            },
        )
    };
    assert!(ack(None).unwrap_err().contains("--host"));
    ack(Some("fixture-local")).unwrap();
    assert!(store
        .read()
        .unwrap()
        .finding(&row.id)
        .unwrap()
        .ack
        .is_some());
    assert!(emitter
        .read()
        .unwrap()
        .finding(&row.id)
        .unwrap()
        .ack
        .is_none());
    ack(Some("fixture-remote")).unwrap();
    assert!(emitter
        .read()
        .unwrap()
        .finding(&row.id)
        .unwrap()
        .ack
        .is_some());
}

#[test]
fn inbox_source_authority_resolves_only_verified_local_assignments() {
    let local = authority_fixture_target("fixture-local", &["fixture-alias"]);
    let mut verified = cause_finding("fixture-alias", "current", 100, 1, &["overseer"]);
    let retired = cause_finding("fixture-retired", "old", 100, 1, &["overseer"]);
    let config = fixture_config(&verified.check, 3600, OWNER).unwrap();
    let ownership = InboxOwnership::new(Some(&config), &local, &[], &[]);
    let lines = inbox_text(vec![&verified, &retired], &ownership, 200, true, false);
    assert!(lines
        .iter()
        .any(|line| line.contains(&verified.id) && line.contains("owner=routing")));
    assert!(lines
        .iter()
        .any(|line| line.contains(&retired.id) && line.contains("owner=unavailable")));
    verified.check = "fixture-removed".into();
    assert!(
        inbox_text(vec![&verified], &ownership, 200, true, false)[0].contains("owner=unavailable")
    );
}

#[test]
fn inbox_source_authority_pinned_receiver_rejects_migrated_rows() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(temp.path());
    let mirror = authority_fixture_target("fixture-mirror", &[]);
    let row = cause_finding("fixture-emitter", "fixture-alarm", 100, 1, &["overseer"]);
    store_finding(&store.root, &row);
    for asserted_host in ["fixture-emitter", "fixture-mirror"] {
        let result = acknowledge(
            &store,
            (&mirror, 200),
            &row.id,
            &[
                ("--item", "fixture:ACK"),
                ("--host", asserted_host),
                ("--local-only", ""),
                ("--opening", "0:100"),
            ]
            .into(),
            || panic!("a pinned write cannot look up other hosts"),
            |_, _| panic!("a pinned write cannot fetch other inboxes"),
            |_, _, _, _, _| panic!("a pinned write cannot forward"),
        );
        assert!(result.is_err());
        assert!(store
            .read()
            .unwrap()
            .finding(&row.id)
            .unwrap()
            .ack
            .is_none());
    }
}
