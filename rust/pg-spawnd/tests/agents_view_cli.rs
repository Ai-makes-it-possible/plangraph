//! The published inventory of the real command, held against the shared schema.
#![cfg(target_os = "linux")]
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn put(home: &Path, path: &str, value: Value) {
    let path = home.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, value.to_string()).unwrap();
}

fn keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<_> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

fn listed<'a>(schema: &'a Value, lists: &[&str]) -> Vec<&'a str> {
    let mut all: Vec<_> = lists
        .iter()
        .flat_map(|list| schema[list].as_array().unwrap())
        .map(|value| value.as_str().unwrap())
        .collect();
    all.sort_unstable();
    all
}

#[test]
fn the_schema_accepts_the_real_output_and_a_silent_host_keeps_its_data() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    put(
        path,
        "state/runs/run-one/record.json",
        json!({"run_id":"run-one","status":"running","item_key":"proj:ITEM","started":1}),
    );
    fs::write(path.join("words.txt"), "# none\n").unwrap();
    put(
        path,
        "overflow.json",
        json!({"hosts":{"far":{"ssh":"far.invalid","spawner_src":"/x"}}}),
    );
    put(
        path,
        ".local/state/plangraph/agents-view.json",
        json!({"hosts":[{"host":"far","readable":true,"collected_at":"2026-01-01T00:00:00Z",
            "agents":[{"name":"remote-worker","item":"proj:OTHER","state":"running"}],
            "disks":[{"name":"/","used_gb":1.0,"free_gb":2.0,"total_gb":3.0,"watched":true,
                "reason":null}]}]}),
    );
    // No ssh on the search path: the remote host cannot answer.
    let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .args(["agents-view", "--json", "--write"])
        .env_clear()
        .env("HOME", path)
        .env("HOSTNAME", "here")
        .env("PATH", path)
        .env("PLANGRAPH_SPAWN_STATE", path.join("state"))
        .env("PLANGRAPH_OVERFLOW_HOSTS", path.join("overflow.json"))
        .env("PLANGRAPH_SCRUB_WORDS", path.join("words.txt"))
        .env("PLANGRAPH_AGENTS_PROC", path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let data: Value = serde_json::from_slice(&output.stdout).unwrap();
    let schema: Value = serde_json::from_str(include_str!(
        "../../../src/plangraph/web/agents_schema.json"
    ))
    .unwrap();
    let stored: Value = serde_json::from_slice(
        &fs::read(path.join(".local/state/plangraph/agents-view.json")).unwrap(),
    )
    .unwrap();
    for view in [&data, &stored] {
        let hosts = view["hosts"].as_array().unwrap();
        assert_eq!(hosts.len(), 2);
        for host in hosts {
            // No computer here has a drive that limits it, so that field is not there.
            let mut fields = listed(&schema, &["host_fields"]);
            fields.retain(|field| *field != "limited_by_drive");
            assert_eq!(keys(host), fields);
            if let Some(reason) = host["reason"].as_str() {
                assert!(listed(&schema, &["reasons"]).contains(&reason), "{reason}");
            }
            for failed in host["failed_sources"].as_array().unwrap() {
                let source = failed["source"].as_str().unwrap();
                let reason = failed["reason"].as_str().unwrap();
                let reasons = listed(&schema["failed_sources"], &[source]);
                assert!(reasons.contains(&reason), "{source} {reason}");
            }
            for row in host["agents"].as_array().unwrap() {
                assert_eq!(keys(row), listed(&schema, &["fields", "data_fields"]));
            }
        }
        assert_eq!(hosts[0]["agents"][0]["project"], "proj");
        assert_eq!(hosts[0]["agents"][0]["state"], "unknown");
        assert_eq!(hosts[1]["reason"], "ssh_failed");
        assert_eq!(hosts[1]["collected_at"], "2026-01-01T00:00:00Z");
        assert_eq!(hosts[1]["agents"][0]["name"], "remote-worker");
        assert_eq!(hosts[1]["agents"][0]["stale"], true);
        // This computer lists its own disks, the silent one keeps those it had.
        let own = hosts[0]["disks"].as_array().unwrap();
        let kept = hosts[1]["disks"].as_array().expect("the kept disks");
        assert!(!own.is_empty() && kept.len() == 1, "{own:?} {kept:?}");
        for disk in own.iter().chain(kept) {
            assert_eq!(keys(disk), listed(&schema, &["disk_fields"]));
        }
        assert_eq!(kept[0]["used_gb"], 1.0);
    }
}

#[test]
fn a_written_inventory_is_named_in_one_line() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    put(
        path,
        "state/runs/run-one/record.json",
        json!({"run_id":"run-one","status":"running"}),
    );
    fs::write(path.join("words.txt"), "# none\n").unwrap();
    put(
        path,
        "overflow.json",
        json!({"hosts":{"far":{"ssh":"far.invalid","spawner_src":"/x"}}}),
    );
    let run = |flags: &[&str]| {
        // No ssh on the search path: the remote host cannot answer.
        let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .arg("agents-view")
            .args(flags)
            .env_clear()
            .env("HOME", path)
            .env("HOSTNAME", "here")
            .env("PATH", path)
            .env("PLANGRAPH_SPAWN_STATE", path.join("state"))
            .env("PLANGRAPH_OVERFLOW_HOSTS", path.join("overflow.json"))
            .env("PLANGRAPH_SCRUB_WORDS", path.join("words.txt"))
            .env("PLANGRAPH_AGENTS_PROC", path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(
        run(&["--write"]),
        "agents-view: hosts read 1 of 2, rows 1, failed sources: here claude-jobs, here sessions\n"
    );
    let stored = path.join(".local/state/plangraph/agents-view.json");
    let stored: Value = serde_json::from_str(&fs::read_to_string(stored).unwrap()).unwrap();
    assert_eq!(
        stored["hosts"][0]["agents"][0]["name"], "run-one",
        "{stored}"
    );
    // The whole inventory is still printed where it is asked for.
    let printed: Value = serde_json::from_str(&run(&["--write", "--json"])).unwrap();
    assert_eq!(printed["hosts"][0]["host"], "here", "{printed}");
}

/// The installed publication command removes telemetry even from previously stored inventories.
#[test]
fn agents_view_publish_omits_private_session_summaries() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let secret = "fixture-token";
    let inventory = ".local/state/plangraph/agents-view.json";
    put(
        path,
        inventory,
        json!({"hosts":[{"host":"sample-node","readable":true,"agents":[],
            "harness_sessions":{"complete":true,"records":[
                {"id":"0123456701234567","branch":secret,"started":1,"last":2}
            ]},"extra":secret}]}),
    );
    fs::write(path.join("words.txt"), "# none\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .env_clear()
        .env("HOME", path)
        .env("PLANGRAPH_SCRUB_WORDS", path.join("words.txt"))
        .args(["agents-view", "--publish"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let published = String::from_utf8(output.stdout).unwrap();
    assert!(published.contains("sample-node"));
    assert!(!published.contains(secret));
    assert!(!published.contains("harness_sessions"));
    assert!(fs::read_to_string(path.join(inventory))
        .unwrap()
        .contains(secret));
}

/// Real transcript collection and the private controller write use the same summaries.
#[test]
fn agents_view_collects_both_harnesses_into_the_private_inbox() {
    use pg_worker_core::{
        git_test_support,
        resource_history::{harness, HOUR},
    };
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let checkout = root.join("checkout");
    let branch = "codex/batch-sync/fixture/area/tree";
    fs::create_dir(&checkout).unwrap();
    for args in [
        &["init", "-q", "-b", branch][..],
        &["remote", "add", "origin", "https://github.com/fixture/repo"],
    ] {
        assert!(git_test_support::command(&checkout)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    fs::write(
        checkout.join("BRIEF.md"),
        "Plan item: fixture:HARNESS-ITEM\n",
    )
    .unwrap();
    fs::write(root.join("words.txt"), "# none\n").unwrap();
    put(root, "overflow.json", json!({"hosts":{}}));
    put(
        root,
        "state/runs/fixture/record.json",
        json!({"status":"completed","role":"review",
        "item_key":"fixture:REVIEW-ITEM","session_id":"01234567-0123-4567-8123-0123456789ac"}),
    );
    let activity = chrono::Utc::now();
    let now = activity.to_rfc3339();
    let codex = "01234567-0123-4567-8123-0123456789ab";
    let claude = "01234567-0123-4567-8123-0123456789ac";
    let codex_path = ".codex/sessions/2026/01/01/rollout-fixture.jsonl";
    put(
        root,
        codex_path,
        json!({"type":"session_meta","timestamp":now,
        "payload":{"id":codex,"cwd":checkout}}),
    );
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(root.join(codex_path))
        .unwrap();
    writeln!(
        file,
        "\n{}",
        json!({"type":"turn_context","timestamp":now,"payload":{"model":"fixture-nightly"}})
    )
    .unwrap();
    writeln!(
        file,
        "{}",
        json!({"type":"event_msg","timestamp":now,"payload":{"type":"task_complete"}})
    )
    .unwrap();
    let claude_path = ".claude/projects/fixture/session.jsonl";
    put(
        root,
        claude_path,
        json!({"type":"assistant","timestamp":now,"sessionId":claude,
        "cwd":checkout,"message":{"id":"fixture-message","model":"Q8w2Z7",
        "usage":{"input_tokens":2,"output_tokens":1}}}),
    );
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(root.join(claude_path))
        .unwrap();
    writeln!(file).unwrap();
    let run = |flags: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .arg("agents-view")
            .args(flags)
            .env_clear()
            .env("HOME", root)
            .env("HOSTNAME", "fixture")
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("PLANGRAPH_AGENTS_PROC", root)
            .env("PLANGRAPH_SPAWN_STATE", root.join("state"))
            .env("PLANGRAPH_OVERFLOW_HOSTS", root.join("overflow.json"))
            .env("PLANGRAPH_SCRUB_WORDS", root.join("words.txt"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    for flags in [&["--local", "--json"][..], &["--json"]] {
        let public = run(flags);
        assert!(public["hosts"][0].get(harness::SOURCE).is_none());
    }
    let checkpoint = root.join(".local/state/plangraph");
    for name in [
        "agents-harness-cursors.json",
        "agents-harness-cursors.lock",
        "agents-harness-offers.json",
    ] {
        assert!(
            !checkpoint.join(name).exists(),
            "ordinary inventory wrote {name}"
        );
    }
    // A busy computer can time out, and a later run takes the sessions up.
    let read = |page: &Value| {
        let records = page["hosts"][0][harness::SOURCE]["records"].as_array();
        records.is_some_and(|records| records.len() == 2)
    };
    let private_page = || {
        (0..20)
            .map(|_| run(&["--local", "--json", "--settings-receipts"]))
            .find(read)
            .expect("a collection within its time")
    };
    let wire = private_page();
    let encoded = wire.to_string();
    for private in ["/fixture/area/tree", "fixture-nightly", "Q8w2Z7"] {
        assert!(!encoded.contains(private));
    }
    let records = wire["hosts"][0][harness::SOURCE]["records"]
        .as_array()
        .unwrap();
    assert_eq!(records.len(), 2, "{wire}");
    assert!(records.iter().all(|row| row["model"] == "unknown"));
    assert!(checkpoint.join("agents-harness-offers.json").is_file());
    let repository = harness::repository_tag("github.com", "fixture/repo");
    assert!(repository.is_some());
    let inbox = (0..20)
        .find_map(|_| {
            // Each run writes its own inbox, so none passes by what an earlier one stored.
            let _ = fs::remove_file(root.join(harness::INBOX));
            let written = run(&["--write", "--json"]);
            assert!(written["hosts"][0].get(harness::SOURCE).is_none());
            let inbox = harness::Inbox::load(&root.join(harness::INBOX)).ok()?;
            let mut rows = inbox.rows.values();
            let resolved = rows.all(|row| row.session.repository == repository);
            (inbox.rows.len() == 2 && resolved).then_some(inbox)
        })
        .expect("both sessions and their repository in the inbox");
    let session = |id| &inbox.rows[&harness::session_tag(id)].session;
    assert_eq!(session(codex).role.as_deref(), Some("implement"));
    assert_eq!(session(codex).branch, harness::branch_tag(branch));
    assert_eq!(session(codex).item.as_deref(), Some("fixture:HARNESS-ITEM"));
    let last = activity.timestamp();
    assert_eq!(session(codex).last, Some(last));
    assert_eq!(session(codex).turn_ended, Some(last));
    assert_eq!(session(codex).ended, None);
    assert!(!session(codex).scan_pending);
    // Replay the same wire evidence at the idle boundary without waiting for wall time.
    let mut replay = harness::Inbox::default();
    let codex_tag = harness::session_tag(codex);
    for (observed, end) in [(last + HOUR - 1, None), (last + HOUR, Some(last))] {
        replay.receive(
            "fixture",
            true,
            harness::Page::read(&wire["hosts"][0][harness::SOURCE]),
            observed,
        );
        assert_eq!(replay.rows[&codex_tag].session.ended, end);
    }
    assert_eq!(session(claude).role.as_deref(), Some("review"));
    assert_eq!(session(claude).tokens.unwrap().total, 3);
    assert!(!run(&["--publish"]).to_string().contains("HARNESS-ITEM"));
    let stored = fs::read_to_string(root.join(harness::INBOX)).unwrap();
    assert!(!stored.contains(&checkout.to_string_lossy().to_string()));
    assert!(!stored.contains("/fixture/area/tree"));
    // A bad record in either role source withholds branch inference and preserves known roles.
    for path in [
        "state/runs/unreadable/record.json",
        "state/sessions/unreadable.json",
    ] {
        let failed = root.join(path);
        fs::create_dir_all(failed.parent().unwrap()).unwrap();
        fs::write(&failed, "{").unwrap();
        let reply = private_page();
        let page = harness::Page::read(&reply["hosts"][0][harness::SOURCE]).unwrap();
        assert!(!page.coverage.complete);
        assert_eq!(page.coverage.reason.as_deref(), Some("roles_unavailable"));
        let row = |id: &str| {
            page.records
                .iter()
                .find(|row| row.id == harness::session_tag(id))
                .unwrap()
        };
        assert_eq!(row(codex).role.as_deref(), Some("unknown"));
        assert_eq!(row(claude).role.as_deref(), Some("review"));
        fs::remove_file(failed).unwrap();
    }
}

include!("agents_view_cli/receipts.rs");
