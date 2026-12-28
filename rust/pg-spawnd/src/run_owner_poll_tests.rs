use super::*;
use std::{fs, process::Command};

#[test]
fn polling_interval_tracks_open_runs() {
    let state = tempfile::tempdir().unwrap();
    let empty = View::default();
    assert_eq!(poll_interval(false, &empty), Duration::from_secs(25));
    assert!(Duration::from_secs(FRESH_SECONDS as u64) > IDLE_INTERVAL + QUERY_BUDGET);

    let running = json!({"run_id":"run-open","status":"running","started":1});
    let mut snapshot = Snapshot::default();
    snapshot
        .hosts
        .entry("fixture-owner".into())
        .or_default()
        .runs
        .insert("run-open".into(), running.clone());
    let active = View::from_snapshot(snapshot);
    assert_eq!(poll_interval(false, &active), Duration::from_secs(5));

    let path = state.path().join("runs/run-open/record.json");
    lifecycle::publish(state.path(), &path, &running).unwrap();
    let local_open = || settle_mirrors(state.path(), &empty, QUERY_BUDGET);
    assert_eq!(poll_interval(local_open(), &empty), Duration::from_secs(5));
    lifecycle::publish(
        state.path(),
        &path,
        &json!({
            "run_id":"run-open","status":"completed","ended":2,
        }),
    )
    .unwrap();
    assert_eq!(poll_interval(local_open(), &empty), Duration::from_secs(25));
}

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
*) touch "$0.polled"
   case "$*" in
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
    let polled = root.join("adapter.polled");
    fs::remove_file(&polled).unwrap();
    request_refresh(&state);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !polled.is_file() {
        assert!(
            Instant::now() < deadline,
            "refresh did not wake the idle poller"
        );
        thread::sleep(Duration::from_millis(10));
    }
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
            implicit_launch: None,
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

/// A directly started writer is imported only from its registered host and only after its copy is durable.
#[test]
fn daemon_imports_a_worker_only_batch_and_refuses_a_foreign_row() {
    use pg_worker_core::run::chain_record::{self, Landing, Receipt, Vote};

    const CHILD: &str = "PG_TEST_WORKER_ONLY_BATCH";
    if std::env::var_os(CHILD).is_none() {
        let root = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
            .env(CHILD, root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    }
    let root = PathBuf::from(std::env::var_os(CHILD).unwrap());
    let worker = root.join("worker");
    let controller = root.join("controller");
    let run = "run-workeronly";
    let head = "a".repeat(40);
    let base = "b".repeat(40);
    let relative = Path::new("runs/run-workeronly/record.json");
    let record = json!({"run_id":run,"host":"a","role":"implement","status":"completed","final_head":head,"started":1,"ended":2,"exit_code":0});
    lifecycle::publish(&worker, &worker.join(relative), &record).unwrap();
    let mut common = json!({"schema":1,"batch_id":run,"writer_run_id":run,"repository":"demo/repo",
        "items":[{"key":"demo:ONE","revision":"r1"}],"time":"2026-12-26T12:00:00Z","attempt":1});
    common["state"] = json!("handed over");
    let mut landing = common.clone();
    landing["number"] = json!(7);
    landing["reviewed_head"] = json!(head);
    landing["since"] = common["time"].clone();
    chain_record::write(
        &worker,
        &serde_json::from_value::<Receipt<Landing>>(landing).unwrap(),
    )
    .unwrap();
    common["state"] = json!("accepted");
    common["head"] = json!(head);
    common["basis"] = json!({"base":base,"head":head});
    common["writer_families"] = json!(["openai"]);
    common["seats"] = json!([{"computer":"fixture-reader","run_id":"run-review","served_family":"anthropic",
        "served_model":"claude-sonnet-5-6","from":base,"through":head,"verdict":"ACCEPT","high":0,"med":0,"low":0,"guarded_paths":""}]);
    common["waiting"] = json!([]);
    common["witnesses"] = json!({"run-review":"witnessed"});
    let vote = serde_json::from_value::<Receipt<Vote>>(common).unwrap();
    chain_record::write(&worker, &vote).unwrap();
    let page = lifecycle::page(&worker, 0).unwrap();
    let mut forged = page.clone();
    for row in forged["rows"].as_array_mut().unwrap() {
        row["host"] = json!("fixture-foreign");
    }
    let lock = controller.join(relative).with_file_name("record.json.lock");
    let accept = |snapshot: &mut Snapshot, page: Value| {
        apply(
            &controller,
            snapshot,
            &serde_json::Map::from_iter([("a".into(), page)]),
            &mut BTreeSet::new(),
            true,
        );
    };
    let mut snapshot = Snapshot::default();
    accept(&mut snapshot, page.clone());
    assert_eq!(snapshot.hosts["a"].cursor, 0);
    assert!(snapshot.hosts["a"].current_at.is_none());
    assert!(!controller.join(relative).exists());
    pg_worker_core::git_test_support::host_registry(&root.join("config"), &root, &root);
    accept(&mut Snapshot::default(), forged);
    assert!(!controller.join("runs").exists());
    fs::create_dir_all(&lock).unwrap();
    accept(&mut snapshot, page.clone());
    assert_eq!(snapshot.hosts["a"].cursor, 0);
    assert!(!controller.join(relative).exists());
    fs::remove_dir(lock).unwrap();
    accept(&mut snapshot, page.clone());
    assert_eq!(
        snapshot.hosts["a"].cursor,
        page["next_cursor"].as_u64().unwrap()
    );
    let copy = pg_spawnd::record_file::read_json(&controller.join(relative)).unwrap();
    assert!(is_origin_copy(&copy));
    assert_eq!(copy["final_head"], head);
    assert_eq!(
        chain_record::review_vote(&controller, &copy).unwrap(),
        Some(vote)
    );
    let receipt = chain_record::read_bound::<Landing>(&controller, run, Some("a"))
        .unwrap()
        .unwrap();
    assert_eq!(receipt.detail.number, 7);
    assert_eq!(receipt.detail.reviewed_head, head);
}

/// Result refresh includes review and check receipts that have no placed checkout.
#[test]
fn records_refresh_remote_roles_without_checkout() {
    const CHILD: &str = "PG_TEST_REMOTE_ROLE_RESULT";
    let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) else {
        let root = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
            .env(CHILD, root.path())
            .env("PG_SPAWND_ADAPTER", root.path().join("adapter"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    };
    pg_worker_core::executable_test_support::write_executable(
        root.join("adapter"),
        r#"#!/bin/sh
test "$3" = result || exit 1
printf '{"run_id":"%s","status":"completed","ended":2}\n' "$4"
"#,
    );
    for role in ["review", "check"] {
        let run = format!("run-{role}");
        let path = root.join("runs").join(&run).join("record.json");
        let row = json!({"run_id":run,"host":"fixture-owner","overflow_remote":true,
            "role":role,"status":"running","started":1});
        lifecycle::publish(&root, &path, &row).unwrap();
        let result = records::read_record(&root, &json!(run))
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(result["status"], "completed", "{role}: {result}");
    }
}
