use super::*;
use std::{fs, process::Command};

#[test]
/// The serving poller updates the projection and settles a receipt without a caller or socket.
fn daemon_polls_and_persists_an_owner_end() {
    const CHILD: &str = "PG_TEST_DAEMON_OWNER_END";
    if std::env::var_os(CHILD).is_none() {
        let fixture = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
            .env(CHILD, fixture.path())
            .env("XDG_CONFIG_HOME", fixture.path().join("config"))
            .env("PG_SPAWND_ADAPTER", fixture.path().join("adapter"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    }
    let root = PathBuf::from(std::env::var_os(CHILD).unwrap());
    let config = root.join("config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("ps-hosts.json"),
        r#"{"hosts":[{"name":"fixture-owner","target":"fixture"}]}"#,
    )
    .unwrap();
    let state = root.join("state");
    let path = state.join("runs/run-fixture/record.json");
    let local = json!({"run_id":"run-fixture", "host":"fixture-owner", "origin_receipt":true,
        "overflow_remote":true, "placed_checkout":"fixture",
        "status":"running", "role":"review", "started":1});
    lifecycle::publish(&state, &path, &local).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.join("adapter"),
        r#"#!/bin/sh
case "$3" in
result) test -f "$0.ready" || exit 1
    printf '%s\n' '{"run_id":"run-fixture","host":"fixture-owner","origin_receipt":true,"overflow_remote":true,"role":"review","status":"completed","started":1,"ended":2,"exit_code":0,"stdout_tail":"VERDICT: PASS","served_family":"fixture-family","fetch_cmd":"fixture-fetch"}'
    ;;
*) case "$*" in
  *'"fixture-owner":1'*) printf '%s\n' '{"hosts":{"fixture-owner":{"rows":[],"next_cursor":1,"more":false}}}';;
  *) printf '%s\n' '{"hosts":{"fixture-owner":{"rows":[{"seq":1,"run_id":"run-fixture","role":"review","status":"completed","started":1,"ended":2,"exit_code":0}],"next_cursor":1,"more":false}}}';;
esac ;;
esac
"#,
    );
    let directory = configured(&state).unwrap();
    assert_eq!(
        View::refresh(&state, QUERY_BUDGET).project(local)["status"],
        "completed"
    );
    assert!(directory.join(READER_PROJECTION).is_file());
    assert!(!directory.join(DAEMON_PROJECTION).exists());
    fs::write(
        directory.join(DAEMON_PROJECTION),
        json!({"imports_tracked": true, "hosts": {"fixture-owner": {"cursor": 1, "runs": {}}}})
            .to_string(),
    )
    .unwrap();
    let reader = lock(&directory).unwrap().unwrap();
    let _watch = Poller::start(&state).expect("daemon took ownership of polling");
    drop(reader);
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let row = records::read_record_file(&path)
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        if row["receipt_outstanding"] == true {
            assert!(row["ended"].is_null());
            assert_eq!(row["status"], "completed");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "daemon did not observe the owner end {row}"
        );
        thread::sleep(Duration::from_millis(10));
    }
    fs::write(root.join("adapter.ready"), "").unwrap();
    loop {
        let row = records::read_record_file(&path)
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        if row["ended"] == 2 {
            assert_eq!(row["owner_freshness"], "current");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "daemon did not settle the receipt {row}"
        );
        thread::sleep(Duration::from_millis(10));
    }
    fs::remove_file(root.join("adapter.ready")).unwrap();
    let result = records::read_record(&state, &json!("run-fixture"))
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(result["stdout_tail"], "VERDICT: PASS");
    assert_eq!(result["served_family"], "fixture-family");
    assert_eq!(result["fetch_cmd"], "fixture-fetch");
    assert!(state.join("run-lifecycle/owner-projection.json").is_file());
}

#[test]
/// A lifecycle page stays retryable until its bound chain files can be saved.
fn daemon_retries_a_chain_import_without_advancing_the_cursor() {
    use pg_worker_core::run::chain_record::{self, Admission, Common, Item, Receipt, Step};
    let owner = tempfile::tempdir().unwrap();
    let origin = tempfile::tempdir().unwrap();
    let run = "run-fixture";
    let run_path = "runs/run-fixture/record.json";
    let row = json!({"run_id":run, "host":"fixture-owner", "status":"running", "role":"implement", "started":1});
    lifecycle::publish(owner.path(), &owner.path().join(run_path), &row).unwrap();
    let mut mirror = row;
    mirror["origin_receipt"] = json!(true);
    lifecycle::publish(origin.path(), &origin.path().join(run_path), &mirror).unwrap();
    let receipt = Receipt {
        common: Common {
            schema: 1,
            batch_id: "fixture".into(),
            writer_run_id: run.into(),
            repository: "demo/repo".into(),
            time: chrono::Utc::now(),
            attempt: 1,
            items: vec![Item {
                key: "demo:ONE".into(),
                revision: "r1".into(),
            }],
            state: "admitted".into(),
            reason: None,
        },
        detail: Admission {
            launch_claimed: Default::default(),
            claimant: "fixture".into(),
            epochs: [("demo:ONE".into(), 7)].into(),
            computer: "fixture-owner".into(),
            branch: "refs/heads/lane/fixture".into(),
            base_commit: "1".repeat(40),
            reserved_head: None,
        },
    };
    chain_record::write(owner.path(), &receipt).unwrap();
    let page = lifecycle::page(owner.path(), 0).unwrap();
    assert!(page["rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["chain"][Admission::FILE].is_object()));
    let hosts = serde_json::Map::from_iter([("fixture-owner".into(), page.clone())]);
    let directory = origin.path().join("runs/run-fixture/chain");
    fs::create_dir_all(&directory).unwrap();
    let broken = directory.join(Admission::FILE);
    fs::write(&broken, "{").unwrap();

    let mut snapshot = Snapshot::default();
    apply(
        origin.path(),
        &mut snapshot,
        &hosts,
        &mut BTreeSet::new(),
        true,
    );
    let projected = &snapshot.hosts["fixture-owner"];
    assert_eq!(projected.cursor, 0);
    assert!(projected.current_at.is_none());
    fs::remove_file(broken).unwrap();
    apply(
        origin.path(),
        &mut snapshot,
        &hosts,
        &mut BTreeSet::new(),
        true,
    );
    assert_eq!(
        snapshot.hosts["fixture-owner"].cursor,
        page["next_cursor"].as_u64().unwrap()
    );
    assert_eq!(
        chain_record::read::<Admission>(origin.path(), run).unwrap(),
        Some(receipt)
    );
    assert!(!chain_record::owned(origin.path(), run, false).contains_key(Admission::FILE));
}

/// A non-writer receives the landing and sends only its own install via the same daemon import.
#[test]
fn daemon_imports_release_steps_without_a_writer_snapshot() {
    use pg_worker_core::{
        hosts::HostRegistry,
        run::chain_record::{
            self, Activation, Common, Install, Item, Landing, LandingQueue, Receipt, SCHEMA,
        },
    };
    let host = |id: &str, controller: bool| {
        json!({
            "id": id, "aliases": [], "transport": "local", "os": "linux",
            "state_dir": "/fixture/state", "orchestration_only": controller,
            "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1, "mem_floor_mb": 1},
            "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1, "roles": ["orchestrate"],
            "repos": {}
        })
    };
    let registry = |id: &str| {
        HostRegistry::from_json_str(
            &json!({
                "version": 1, "self": id,
                "hosts": [host("node-a", true), host("node-b", false), host("node-c", false)]
            })
            .to_string(),
        )
        .map_err(|err| err.to_string())
    };
    let controller = tempfile::tempdir().unwrap();
    let installer = tempfile::tempdir().unwrap();
    let run = "run-fixture";
    let merge = "a".repeat(40);
    let now = chrono::Utc::now();
    let landing = Receipt {
        common: Common {
            schema: SCHEMA,
            batch_id: run.into(),
            writer_run_id: run.into(),
            repository: "fixture/repo".into(),
            time: now,
            attempt: 1,
            state: "merged".into(),
            items: vec![Item {
                key: "fixture:ONE".into(),
                revision: "r1".into(),
            }],
            reason: None,
        },
        detail: LandingQueue {
            landing: Landing {
                number: 1,
                reviewed_head: merge.clone(),
                merge_run_id: Some("1".into()),
                merge_commit: Some(merge.clone()),
                merge_time: Some(now),
                since: now,
            },
        },
    };
    chain_record::write(controller.path(), &landing).unwrap();
    let page = lifecycle::page(controller.path(), 0).unwrap();
    import_chain(installer.path(), "node-a", &page, || registry("node-b")).unwrap();
    assert_eq!(
        chain_record::read(installer.path(), run).unwrap(),
        Some(landing.clone())
    );
    assert!(!installer
        .path()
        .join("runs/run-fixture/record.json")
        .exists());

    let install = Receipt {
        common: Common {
            state: "installed".into(),
            ..landing.common
        },
        detail: Install {
            entries: vec![Activation::watched(
                "fixture:ONE".into(),
                merge.clone(),
                "node-b".into(),
                "activation-1".into(),
                merge,
                1,
                "b".repeat(64),
            )],
        },
    };
    chain_record::write(installer.path(), &install).unwrap();
    let page = lifecycle::page(installer.path(), 0).unwrap();
    assert!(
        import_chain(controller.path(), "node-unknown", &page, || registry(
            "node-a"
        ))
        .is_err()
    );
    assert!(import_chain(controller.path(), "node-c", &page, || registry("node-a")).is_err());
    let mut malformed = page.clone();
    malformed["rows"][0]["chain"]["install.json"]["entries"][0]["computer"] = json!("../node-b");
    assert!(
        import_chain(controller.path(), "node-b", &malformed, || registry(
            "node-a"
        ))
        .is_err()
    );
    import_chain(controller.path(), "node-b", &page, || registry("node-a")).unwrap();
    let copies = chain_record::read_installs(controller.path(), run).unwrap();
    assert_eq!(copies.get("node-b", Some("node-a")), Some(&install));
    assert!(copies.get("node-c", Some("node-a")).is_none());
    let mut view = super::super::Owner::default();
    assert_eq!(
        view.apply(&page, |_| panic!("unexpected run row")),
        Some(false)
    );
    assert!(view.runs.is_empty());
}
