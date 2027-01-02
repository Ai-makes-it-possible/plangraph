use super::super::deadline::Deadlines;
use super::*;
use std::cell::RefCell;
use std::time::Duration;

/// Only a body-less snapshot read refused 503 unavailable waits, three times, then gives up.
#[test]
fn snapshot_retry_waits_only_for_a_snapshot_read_refused_as_unavailable() {
    let refused =
        "keeper HTTP error: http=503 error=unavailable msg=snapshot generation unavailable";
    for (tries, secs) in [(0, 2), (1, 4), (2, 8)] {
        assert_eq!(
            snapshot_retry_wait("snapshot?fmt=json", false, refused, tries),
            Some(Duration::from_secs(secs))
        );
    }
    assert_eq!(
        snapshot_retry_wait("snapshot?fmt=json", false, refused, 3),
        None
    );
    assert_eq!(snapshot_retry_wait("snapshot", true, refused, 0), None);
    assert_eq!(
        snapshot_retry_wait("claim?fmt=json", false, refused, 0),
        None
    );
    let quoted = "keeper HTTP error: http=409 error=stale msg=was http=503 error=unavailable";
    assert_eq!(snapshot_retry_wait("snapshot", false, quoted, 0), None);
    let other = "keeper HTTP error: http=409 error=stale msg=x";
    assert_eq!(snapshot_retry_wait("snapshot", false, other, 0), None);
}

/// The lookup never gets more than 20 seconds or the remaining launch time.
#[test]
fn listing_uses_at_most_twenty_seconds_of_the_shared_launch_window() {
    let start = Instant::now();
    let launch = start + Duration::from_secs(50);
    let _guard = Deadlines {
        work: launch,
        launch,
        hard: launch + Duration::from_secs(20),
    }
    .install();

    assert_eq!(
        listing_deadline(start),
        Some(start + Duration::from_secs(20))
    );
    assert_eq!(
        listing_deadline(start + Duration::from_secs(40)),
        Some(launch)
    );
    assert_eq!(listing_deadline(launch), None);
}

#[test]
fn each_release_gets_a_share_of_the_remaining_hard_window() {
    let start = Instant::now();
    let hard = start + Duration::from_secs(30);
    assert_eq!(
        release_until(hard, start, 3),
        start + Duration::from_secs(10)
    );
    assert_eq!(
        release_until(hard, start, 1),
        start + Duration::from_secs(20)
    );
    assert_eq!(release_until(hard, hard, 2), hard);
}

#[test]
fn request_limit_rounds_up_and_refuses_after_the_deadline() {
    let now = Instant::now();
    assert_eq!(
        request_limit(now + Duration::from_millis(3200), now, 20),
        Some(4)
    );
    assert_eq!(
        request_limit(now + Duration::from_secs(60), now, 20),
        Some(20)
    );
    let _guard = Deadlines {
        work: now,
        launch: now,
        hard: now,
    }
    .install();
    assert_eq!(
        Keeper { env: &Env::new() }.call("ready", None).unwrap_err(),
        "tick_deadline"
    );
}

#[test]
fn status_files_are_reserved_exclusively() {
    let dir = tempfile::tempdir().unwrap();
    let wanted = dir.path().join("reviews/status-a-1-e1/status.txt");
    let wanted = wanted.to_str().unwrap();
    let mut a = Adapters {
        keeper: Fake(RefCell::new(vec![])),
        env: &Env::new(),
        repo: dir.path().into(),
        state: dir.path().into(),
        host: "h".into(),
        gate: None,
    };
    let first = a.allocate_status(wanted).unwrap();
    let second = a.allocate_status(wanted).unwrap();
    assert_eq!(first, wanted);
    assert_eq!(second, wanted.replace("-e1/status.txt", "-e1-1/status.txt"));
    assert!(Path::new(&first).is_file() && Path::new(&second).is_file());
}
#[test]
fn python_adapter_uses_the_selected_checkout_before_installed_sources() {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir_all(d.path().join("src/plangraph")).unwrap();
    let extra = d.path().join("extra");
    let env = Env::from([("PYTHONPATH".into(), extra.to_string_lossy().into())]);
    let cmd = python(&env, d.path());
    let path = cmd
        .get_envs()
        .find(|(k, _)| *k == "PYTHONPATH")
        .unwrap()
        .1
        .unwrap();
    assert_eq!(
        std::env::split_paths(path).collect::<Vec<_>>(),
        vec![d.path().join("src"), extra]
    );
}
#[cfg(unix)]
#[test]
fn binary_not_found_releases_claims() {
    let dir = tempfile::tempdir().unwrap();
    pg_worker_core::executable_test_support::write_private_executable(
        dir.path().join("python3"),
        "#!/bin/sh\nexit 1\n",
    );
    let env = Env::from([
        ("PATH".into(), dir.path().to_string_lossy().into()),
        (
            "PLANGRAPH_PYTHON".into(),
            dir.path()
                .join("missing-interpreter")
                .to_string_lossy()
                .into(),
        ),
    ]);
    let mut adapter = Adapters {
        keeper: Fake(RefCell::new(vec![])),
        env: &env,
        repo: dir.path().into(),
        state: dir.path().into(),
        host: "fixture".into(),
        gate: None,
    };
    let error = spawn(
        &json!({"item_key":"plangraph:ITEM"}),
        "fixture",
        &mut adapter,
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.starts_with("spawn failed; claim released:"),
        "{error}"
    );
    assert_eq!(
        adapter.keeper.0.borrow().last().unwrap(),
        &(
            "release?fmt=json".into(),
            Some(json!({"key":"plangraph:ITEM","epoch":19}))
        )
    );
}
#[test]
fn feeder_placement_cannot_overflow_after_local_admission() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    if crate::test_python::cargo_binary("pg-spawnd").is_none() {
        let status = Command::new("cargo")
            .args(["build", "--locked", "-p", "pg-spawnd", "--bin", "pg-spawnd"])
            .current_dir(root.join("rust"))
            .status()
            .unwrap();
        assert!(status.success());
    }
    let mut fixture_python = crate::test_python::command();
    assert!(crate::test_python::use_cargo_binary(
        &mut fixture_python,
        "pg-spawnd"
    ));
    let executable_path = fixture_python
        .get_envs()
        .find_map(|(key, value)| (key == "PATH").then_some(value).flatten())
        .unwrap();
    let d = tempfile::tempdir().unwrap();
    let parent = d.path().join("parent.json");
    fs::write(&parent, r#"{"hosts":{"remote":{}}}"#).unwrap();
    let env = Env::from([(
        "PLANGRAPH_OVERFLOW_HOSTS".into(),
        parent.to_string_lossy().into(),
    )]);
    let script = r#"import json,os
from pathlib import Path
from plangraph.spawner.overflow import decide
c=json.loads(Path(os.environ['PLANGRAPH_OVERFLOW_HOSTS']).read_text())
rows={n:dict(ssh='fake',ok=True,fresh=True,live_runs=0,mem_available_mb=10000,role_mb=2000,floor_mb=3000) for n in c['hosts']}
print(json.dumps(dict(host=decide(100,2000,3000,rows,True).host)))
"#;
    let mut control = python(&env, root);
    control
        .env("PATH", executable_path)
        .env_remove("PG_JAIL_BIN");
    control.args(["-c", script]);
    assert_eq!(output(control).unwrap()["host"], "remote");
    let mut local = python(&env, root);
    local.env("PATH", executable_path).env_remove("PG_JAIL_BIN");
    pin_local(&mut local, d.path()).unwrap();
    local.args(["-c", script]);
    assert!(output(local).unwrap()["host"].is_null());
}
#[test]
fn keeper_response_distinguishes_merge_index_conflicts() {
    for (code, expected) in [
        ("merge_index_expired", MERGE_INDEX_EXPIRED),
        ("merge_index_running", super::http::MERGE_INDEX_RUNNING),
        ("conflict", "item_refused:conflict"),
    ] {
        let raw = format!("{}\n409", json!({"error":code,"msg":"reworded diagnostic"}));
        assert_eq!(
            http_response(raw.as_bytes(), "claim?fmt=json").unwrap_err(),
            expected
        );
    }
}
#[test]
fn keeper_response_distinguishes_item_refusal_and_infrastructure() {
    assert_eq!(
        http_response(b"{\"epoch\":7}\n200", "claim?fmt=json").unwrap()["epoch"],
        7
    );
    assert_eq!(
        http_response(
            b"{\"error\":\"bad_state\",\"msg\":\"private\"}\n409",
            "claim?fmt=json",
        )
        .unwrap_err(),
        "item_refused:bad_state"
    );
    assert!(
        !http_response(b"{\"error\":\"forbidden\"}\n403", "claim?fmt=json")
            .unwrap_err()
            .starts_with("item_refused:")
    );
    assert!(
        !http_response(b"{\"error\":\"bad_state\"}\n500", "claim?fmt=json")
            .unwrap_err()
            .starts_with("item_refused:")
    );
}
struct Fake(RefCell<Vec<(String, Option<Value>)>>);
impl Transport for Fake {
    fn call(&self, v: &str, b: Option<Value>) -> Result<Value, String> {
        self.0.borrow_mut().push((v.into(), b));
        if v.starts_with("feeder_backoff") {
            return Ok(json!({"granted":true,"dispatch":true,"settled":true}));
        }
        Ok(json!({"epoch":19}))
    }
}
#[test]
fn keeper_payloads_match_cli_and_release_claim_epoch() {
    let env = Env::new();
    let temp = tempfile::tempdir().unwrap();
    let mut a = Adapters {
        keeper: Fake(RefCell::new(vec![])),
        env: &env,
        repo: temp.path().into(),
        state: temp.path().into(),
        host: "dell".into(),
        gate: None,
    };
    let epoch = a.claim("plangraph:A").unwrap();
    a.release("plangraph:A", epoch).unwrap();
    assert_eq!(
        *a.keeper.0.borrow(),
        vec![
            ("claim?fmt=json".into(), Some(json!({"key":"plangraph:A"}))),
            (
                "release?fmt=json".into(),
                Some(json!({"key":"plangraph:A","epoch":19}))
            )
        ]
    );
}
struct Snapshot(Value);
impl Transport for Snapshot {
    fn call(&self, _: &str, _: Option<Value>) -> Result<Value, String> {
        Ok(self.0.clone())
    }
}
#[test]
fn rival_is_a_live_claim_on_an_overlapping_file_outside_the_batch() {
    let env = Env::new();
    let temp = tempfile::tempdir().unwrap();
    let future = (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339();
    let past = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
    let snapshot = json!({"items":[
        {"key":"plangraph:ME","state":"claimed","lease_until":future,"note":"files: [\"src/a.rs\"]"},
        {"key":"plangraph:MATE","state":"claimed","lease_until":future,"note":"files: [\"src/a.rs\"]"},
        {"key":"plangraph:LAPSED","state":"claimed","lease_until":past,"note":"files: [\"src/a.rs\"]"},
        {"key":"plangraph:OPEN","state":"open","note":"files: [\"src/a.rs\"]"},
        {"key":"plangraph:ELSEWHERE","state":"claimed","lease_until":future,"note":"files: [\"src/z.rs\"]"},
        {"key":"autoos:FOREIGN","state":"claimed","lease_until":future,"note":"files: [\"src/a.rs\"]"},
        {"key":"plangraph:THEIRS","state":"claimed","lease_until":future,"note":"files: [\"src/a.rs\"]"}]});
    let mut a = Adapters {
        keeper: Snapshot(snapshot),
        env: &env,
        repo: temp.path().into(),
        state: temp.path().into(),
        host: "dell".into(),
        gate: None,
    };
    let files = vec!["src/a.rs".to_owned()];
    let batch = vec!["plangraph:ME".to_owned(), "plangraph:MATE".to_owned()];
    assert_eq!(
        a.rival("plangraph:ME", &files, &batch).unwrap().as_deref(),
        Some("plangraph:THEIRS")
    );
    assert_eq!(a.rival("plangraph:ME", &[], &batch).unwrap(), None);
    let batch = vec!["plangraph:ME".to_owned(), "plangraph:THEIRS".to_owned()];
    assert_eq!(
        a.rival("plangraph:ME", &files, &batch).unwrap().as_deref(),
        Some("plangraph:MATE")
    );
}
#[test]
fn rival_keeps_the_files_assigned_by_its_spec_even_if_its_note_names_older_files() {
    let env = Env::new();
    let temp = tempfile::tempdir().unwrap();
    let specs = temp.path().join("docs/specs");
    std::fs::create_dir_all(&specs).unwrap();
    std::fs::write(
        specs.join("THEIRS.card.yaml"),
        r#"{"cards":{"THEIRS":{"write_set":["src/shared.rs"]}}}"#,
    )
    .unwrap();
    let snapshot =
        json!({"items":[{"key":"plangraph:THEIRS","state":"claimed","files":["src/old.rs"]}]});
    let mut a = Adapters {
        keeper: Snapshot(snapshot),
        env: &env,
        repo: temp.path().into(),
        state: temp.path().into(),
        host: "test".into(),
        gate: None,
    };
    assert_eq!(
        a.rival("plangraph:MINE", &["src/shared.rs".into()], &[])
            .unwrap()
            .as_deref(),
        Some("plangraph:THEIRS")
    );
}
#[test]
fn rival_reserves_a_file_aliased_in_either_spec_or_keeper_note() {
    let env = Env::new();
    let repo = tempfile::tempdir().unwrap();
    let specs = repo.path().join("docs/specs");
    std::fs::create_dir_all(&specs).unwrap();
    std::fs::write(
        specs.join("SPEC.card.yaml"),
        r#"{"cards":{"SPEC":{"write_set":["src//./shared.rs"]}}}"#,
    )
    .unwrap();
    for (key, note) in [
        ("plangraph:SPEC", r#"files: ["src/old.rs"]"#),
        ("plangraph:NOTE", r#"files: ["src//./shared.rs"]"#),
        ("plangraph:PARENT", r#"files: ["src/sub/../shared.rs"]"#),
    ] {
        let snapshot = json!({"items":[{"key":key,"state":"claimed","note":note}]});
        let mut adapter = Adapters {
            keeper: Snapshot(snapshot),
            env: &env,
            repo: repo.path().into(),
            state: repo.path().into(),
            host: "test".into(),
            gate: None,
        };
        assert_eq!(
            adapter
                .rival("plangraph:MINE", &["src/shared.rs".into()], &[])
                .unwrap()
                .as_deref(),
            Some(key)
        );
    }
}

#[test]
fn invalid_or_unreadable_spec_claim_is_a_rival_even_with_a_disjoint_note() {
    let env = Env::new();
    let repo = tempfile::tempdir().unwrap();
    let specs = repo.path().join("docs/specs");
    std::fs::create_dir_all(&specs).unwrap();
    let spec = specs.join("BROKEN.card.yaml");
    let snapshot = json!({"items":[{"key":"plangraph:BROKEN","state":"claimed",
        "note":r#"files: ["src/elsewhere.rs"]"#}]});
    let mut adapter = Adapters {
        keeper: Snapshot(snapshot),
        env: &env,
        repo: repo.path().into(),
        state: repo.path().into(),
        host: "test".into(),
        gate: None,
    };
    for invalid in [b"{".as_slice(), b"\xff"] {
        std::fs::write(&spec, invalid).unwrap();
        assert_eq!(
            adapter
                .rival("plangraph:MINE", &["src/shared.rs".into()], &[])
                .unwrap()
                .as_deref(),
            Some("plangraph:BROKEN")
        );
    }
}

#[test]
fn a_claim_with_unreadable_files_is_a_rival() {
    let env = Env::new();
    let temp = tempfile::tempdir().unwrap();
    let future = (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339();
    let snapshot = json!({"items":[
        {"key":"plangraph:BROKEN","state":"claimed","lease_until":future,"note":"files: {\"invalid\":true}"}]});
    let mut a = Adapters {
        keeper: Snapshot(snapshot),
        env: &env,
        repo: temp.path().into(),
        state: temp.path().into(),
        host: "dell".into(),
        gate: None,
    };
    let files = vec!["src/a.rs".to_owned()];
    assert_eq!(
        a.rival("plangraph:ME", &files, &[]).unwrap().as_deref(),
        Some("plangraph:BROKEN")
    );
}

/// Receipt recovery adopts only a run of the launched roster.
#[cfg(unix)]
#[test]
fn listed_admission_refuses_another_roster_on_the_same_status_path() {
    let dir = tempfile::tempdir().unwrap();
    pg_worker_core::executable_test_support::write_private_executable(
        dir.path().join("python3"),
        "#!/bin/sh\n/bin/cat \"$FIXTURE\"\n",
    );
    let listing = dir.path().join("runs.json");
    let env = Env::from([
        ("PATH".into(), dir.path().to_string_lossy().into()),
        (
            "PLANGRAPH_PYTHON".into(),
            dir.path().join("python3").to_string_lossy().into(),
        ),
        ("FIXTURE".into(), listing.to_string_lossy().into()),
    ]);
    let adapter = Adapters {
        keeper: Fake(RefCell::new(vec![])),
        env: &env,
        repo: dir.path().into(),
        state: dir.path().into(),
        host: "fixture".into(),
        gate: None,
    };
    let card = json!({"item_key":"plangraph:A","writer_status_path":"/fixture/status.txt"});
    for (key, adopted) in [("plangraph:B", false), ("plangraph:A", true)] {
        let run = json!({"run_id":"run-a","role":"implement","status":"running",
            "item_key":key,"writer_status_path":"/fixture/status.txt"});
        std::fs::write(&listing, json!({"runs":[run]}).to_string()).unwrap();
        assert_eq!(adapter.listed_admission(&card).is_some(), adopted, "{key}");
    }
}

/// A dispatch request that never reached the Keeper is no lost answer: it costs no start.
#[cfg(unix)]
#[test]
fn a_dispatch_that_never_left_gives_the_start_back_as_capacity() {
    let dir = tempfile::tempdir().unwrap();
    let claims = BTreeMap::from([("plangraph:A".to_owned(), 19)]);
    let granted = Fake(RefCell::new(vec![]));
    backoff::reserve(&granted, dir.path(), "fixture", &claims, None).unwrap();
    std::fs::write(dir.path().join("token"), "fixture-token").unwrap();
    // Nothing listens on port 1, so the connection is refused before any request.
    let env = Env::from([
        ("PG_URL".into(), "http://127.0.0.1:1".into()),
        (
            "PG_TOKEN_FILE".into(),
            dir.path().join("token").to_string_lossy().into(),
        ),
        ("NO_PROXY".into(), "*".into()),
        ("no_proxy".into(), "*".into()),
    ]);
    let mut adapter = Adapters {
        keeper: Keeper { env: &env },
        env: &env,
        repo: dir.path().into(),
        state: dir.path().into(),
        host: "fixture".into(),
        gate: None,
    };
    let card = json!({"item_key":"plangraph:A","writer_status_path":"/fixture/status.txt"});
    let (_, may_own) = adapter
        .start_with_ownership(&card, "brief", &claims)
        .unwrap_err();
    assert!(!may_own, "no request left this host");
    let attempt = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().contains("attempt-"))
        .expect("the unsettled attempt stays on disk");
    let attempt: Value = serde_json::from_slice(&std::fs::read(attempt).unwrap()).unwrap();
    assert_eq!(attempt["outcome"], "capacity", "{attempt}");
}

/// A token file the feeder cannot read, or a URL curl cannot use, is a fault of this start.
#[cfg(unix)]
#[test]
fn a_local_fault_before_the_dispatch_is_a_failed_start() {
    for (url, token) in [
        ("http://127.0.0.1:1", "absent"),
        ("ftp://127.0.0.1:1", "token"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let claims = BTreeMap::from([("plangraph:A".to_owned(), 19)]);
        let granted = Fake(RefCell::new(vec![]));
        backoff::reserve(&granted, dir.path(), "fixture", &claims, None).unwrap();
        std::fs::write(dir.path().join("token"), "fixture-token").unwrap();
        let env = Env::from([
            ("PG_URL".into(), url.into()),
            (
                "PG_TOKEN_FILE".into(),
                dir.path().join(token).to_string_lossy().into(),
            ),
        ]);
        let mut adapter = Adapters {
            keeper: Keeper { env: &env },
            env: &env,
            repo: dir.path().into(),
            state: dir.path().into(),
            host: "fixture".into(),
            gate: None,
        };
        let card = json!({"item_key":"plangraph:A","writer_status_path":"/fixture/status.txt"});
        let (_, may_own) = adapter
            .start_with_ownership(&card, "brief", &claims)
            .unwrap_err();
        assert!(!may_own, "{url}: no request left this host");
        let attempt = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.to_string_lossy().contains("attempt-"))
            .expect("the unsettled attempt stays on disk");
        let attempt: Value = serde_json::from_slice(&std::fs::read(attempt).unwrap()).unwrap();
        assert_eq!(attempt["outcome"], "failure", "{url}: {attempt}");
    }
}

#[test]
fn waiting_reviews_ignore_dead_runs_and_refuse_a_partial_listing() {
    let snapshot = serde_json::json!({"items":[{"key":"p:A","state":"in_review"}]});
    let run = |stale: bool| serde_json::json!({"role":"review","status":"running","item_key":"p:A","stale":stale});
    let count = |rows: Vec<Value>| waiting_in(&snapshot, serde_json::json!({"runs":rows}));
    assert_eq!(count(vec![run(false)]), Ok(0));
    assert_eq!(count(vec![run(true)]), Ok(1));
    let unreachable = serde_json::json!({"host":"h","status":"unknown"});
    assert!(count(vec![run(false), unreachable]).is_err());
}

/// A Keeper that answers 503 unavailable once and then the snapshot is asked again and read; a
/// deadline shorter than the first wait ends with the refusal after one request.
#[test]
fn a_snapshot_refused_as_unavailable_is_asked_again_through_the_transport() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut buffer = [0u8; 2048];
            let _ = stream.read(&mut buffer);
            let n = counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (status, body) = if n < 2 {
                (
                    "503 Service Unavailable",
                    r#"{"error":"unavailable","msg":"snapshot generation unavailable"}"#,
                )
            } else {
                ("200 OK", r#"{"items":[]}"#)
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("token");
    std::fs::write(&token, "abc123\n").unwrap();
    let mut env = Env::new();
    env.insert("PG_URL".into(), format!("http://127.0.0.1:{port}"));
    env.insert("PG_TOKEN_FILE".into(), token.to_str().unwrap().into());
    // The first request is refused and the wait of 2 s does not fit the 1 s deadline.
    let short = Some(Instant::now() + Duration::from_secs(1));
    let refused = post(&env, "snapshot?fmt=json", None, 5, short).unwrap_err();
    assert!(
        refused.error.contains("http=503 error=unavailable"),
        "{}",
        refused.error
    );
    assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 1);
    // Without a deadline of the caller the next request is refused once more, then read.
    let read = post(&env, "snapshot?fmt=json", None, 20, None)
        .unwrap_or_else(|error| panic!("{}", error.error));
    assert_eq!(read["items"], serde_json::json!([]));
    assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 3);
}
