//! `plangraph land-queue tick` in mode act, with `gh`, `ssh` and `curl` answered from files: each
//! unfit head is refused with its reason, and the complete one is queued once through the real
//! queue admission.
#![cfg(unix)]
#[path = "land_queue_tick/site.rs"]
mod site;
use serde_json::{json, Value};
use site::{write, Site, ITEM};
use std::fs;
use std::time::{Duration, Instant};

fn refusals(record: &Value, number: u64) -> Value {
    record["pulls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["pr"] == number)
        .unwrap_or_else(|| panic!("no row for {number}: {record}"))["refusals"]
        .clone()
}

#[test]
fn each_refusal_names_its_reason() {
    let mut site = Site::new();
    let writer = "Writer: claude-sonnet-5-6";
    let item = format!("Plan-Item: {ITEM}\n{writer}");
    let unknown = format!("Plan-Item: plangraph:NO-SUCH-ITEM\n{writer}");
    let pass = "VERDICT: PASS\n";
    for number in 1..=11 {
        let trailers = match number {
            1 => writer,
            2 => &unknown,
            _ => &item,
        };
        let head = site.pull(number, trailers);
        match number {
            3 => site.review(&"2".repeat(40), "openai", pass),
            4 => site.review(
                &head,
                "openai",
                "HIGH src/4.txt:1 - broken\nVERDICT: REQUEST_CHANGES\n",
            ),
            5 => site.review(&head, "claude", pass),
            _ => site.review(&head, "openai", pass),
        }
        match number {
            6 => site.check(&head, "failure"),
            7 => {
                fs::remove_file(site.home().join(format!("forge/checks-{head}.json"))).unwrap_or(())
            }
            _ => {}
        }
    }
    site.pulls[7]["isDraft"] = json!(true);
    site.pulls[8]["labels"] = json!({"nodes": [{"name": "parked"}]});
    site.pulls[9]["baseRefName"] = json!("beta");

    // A red main refuses also the complete head.
    site.publish("failure", 11);
    let record = site.tick();
    assert_eq!(refusals(&record, 11), json!(["main-red"]), "{record}");

    // A host that does not answer is red deployment evidence, judged by the production guard.
    site.publish("success", 11);
    site.registry(&["away"]);
    let record = site.tick();
    for (number, reason) in [
        (1, "no-item"),
        (2, "no-item"),
        (3, "no-vote"),
        (4, "high"),
        (5, "no-vote"),
        (6, "ci"),
        (7, "ci"),
        (8, "draft"),
        (9, "parked"),
        (10, "base"),
        (11, "deploy"),
    ] {
        let found = refusals(&record, number);
        assert!(
            found.as_array().unwrap().contains(&json!(reason)),
            "{number} {reason}: {record}"
        );
        if number != 4 {
            assert_eq!(found, json!([reason]), "{number}: {record}");
        }
    }
    assert_eq!(site.enqueued(), "");

    // The complete head is queued with its reviewed head, and once.
    site.registry(&[]);
    let record = site.tick();
    assert_eq!(refusals(&record, 11), json!([]), "{record}");
    let sent = site.enqueued();
    assert_eq!(sent.matches("expectedHeadOid:$head").count(), 1, "{sent}");
    assert!(
        sent.contains(&format!("head={}", site.heads[&11])),
        "{sent}"
    );
    let record = site.tick();
    assert_eq!(refusals(&record, 11), json!(["queued-before"]), "{record}");
    assert_eq!(site.enqueued(), sent);
}

/// The production admission records `sent` before its mutation and sends nothing without it.
#[test]
fn a_receipt_the_production_admission_cannot_write_enqueues_nothing() {
    let mut site = Site::new();
    let head = site.pull(1, &format!("Plan-Item: {ITEM}\nWriter: claude-sonnet-5-6"));
    site.review(&head, "openai", "VERDICT: PASS\n");
    site.publish("success", 1);
    write(site.home(), "forge/lose-receipts", "");
    let record = site.tick_with(&[]);
    assert_eq!(record["unreadable"], json!(["queued-json"]), "{record}");
    assert_eq!(site.enqueued(), "");
}

#[test]
fn an_unreadable_token_file_asks_github_nothing() {
    let site = Site::new();
    let missing = site.home().join("no-such-file");
    let record = site.tick_with(&[("PLANGRAPH_GH_TOKEN_FILE", missing.to_str().unwrap())]);
    assert_eq!(record["unreadable"], json!(["token"]), "{record}");
    assert_eq!(refusals(&record, 1), json!(["unreadable"]));
    assert!(record["pulls"][0]["head"].is_null());
    assert!(!site.home().join("forge/calls").exists(), "gh was asked");
}

const PUBLISHER: &[(&str, &str)] = &[
    ("CI_QUEUE_POOL_LABEL", "plangraph-queue-fixture"),
    (
        "CI_QUEUE_CANARY_LABELS",
        r#"{"one":"plangraph-linux-dell"}"#,
    ),
    ("CI_QUEUE_CANARY_RUNS", "[]"),
    ("CI_SELF_HOSTED", "0"),
    ("GITHUB_REPOSITORY_ID", "1"),
];

/// A landing-ready pull and a pool offer of the given age.
fn pool_site(age: i64) -> Site {
    let mut site = Site::new();
    let head = site.pull(1, &format!("Plan-Item: {ITEM}\nWriter: claude-sonnet-5-6"));
    site.review(&head, "openai", "VERDICT: PASS\n");
    site.publish("success", 1);
    let observed_at = chrono::Utc::now().timestamp() - age;
    let pool = json!({"canary_version": 2, "repository_id": 1, "label": "plangraph-queue-fixture",
        "observed_at": observed_at, "expires_at": observed_at + 900, "runners": []});
    site.answer(
        "variables.json",
        &json!([{"name": "CI_QUEUE_LINUX_POOL", "value": pool.to_string()}]),
    );
    site
}

/// Inspect every GitHub request made by the fake executable.
fn forge_calls(site: &Site) -> String {
    fs::read_to_string(site.home().join("forge/calls")).unwrap()
}

/// Two ticks on the same host renew a near-expiry offer once.
#[test]
fn pool_refresh_nearly_expired_is_published_once() {
    let site = pool_site(480);
    std::thread::scope(|scope| {
        let first = scope.spawn(|| site.tick_command(PUBLISHER).output().unwrap());
        let second = site.tick_command(PUBLISHER).output().unwrap();
        assert!(first.join().unwrap().status.success());
        assert!(second.status.success());
    });
    assert_eq!(
        forge_calls(&site)
            .matches("variable set CI_QUEUE_LINUX_POOL")
            .count(),
        1
    );
    assert_eq!(site.tick_with(PUBLISHER)["unreadable"], json!([]));
    assert_eq!(
        forge_calls(&site)
            .matches("variable set CI_QUEUE_LINUX_POOL")
            .count(),
        1
    );
}

/// A default shadow tick reports without writing queue state or refreshing the runner pool.
#[test]
fn pool_refresh_skips_shadow_ticks() {
    let site = pool_site(480);
    let output = site
        .tick_command(PUBLISHER)
        .env_remove("PG_LAND_QUEUE_MODE")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.lines().any(|line| line == "unreadable: []"),
        "{stdout}"
    );
    let state = site.home().join(".local/state/plangraph");
    assert!(!state.join("main-state").exists());
    let queue = state.join("land-queue");
    assert!(!queue.join("last.json").exists());
    assert!(queue.join("shadow.jsonl").is_file());
    assert!(!queue.join("queued.json").exists());
    assert!(!queue.join("checks.json").exists());
    let calls = forge_calls(&site);
    assert!(!calls.contains("variable "), "{calls}");
    assert!(!calls.contains("actions/runners"), "{calls}");
}

/// A fresh offer needs no refresh, and absent settings need no GitHub pool read.
#[test]
fn pool_refresh_skips_fresh_offers_and_unconfigured_hosts() {
    let fresh = pool_site(60);
    assert_eq!(fresh.tick_with(PUBLISHER)["unreadable"], json!([]));
    assert!(forge_calls(&fresh).contains("variable list"));
    assert!(!forge_calls(&fresh).contains("actions/runners"));
    assert!(!forge_calls(&fresh).contains("variable set"));

    let unconfigured = pool_site(480);
    let output = unconfigured.tick_command(&[]).output().unwrap();
    assert_eq!(unconfigured.record(&output)["unreadable"], json!([]));
    assert!(!forge_calls(&unconfigured).contains("variable "));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("pool refresh"));
}

/// Failure and timeout are visible once, after this tick already queued the eligible head.
#[test]
fn pool_refresh_failure_or_hang_leaves_landing_done() {
    for mode in ["pool-fail", "pool-hang"] {
        let site = pool_site(480);
        write(site.home(), &format!("forge/{mode}"), "");
        let started = Instant::now();
        let output = site.tick_command(PUBLISHER).output().unwrap();
        assert!(started.elapsed() < Duration::from_secs(45), "{mode}");
        assert_eq!(site.record(&output)["pulls"][0]["queued"], true);
        let log = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            log.lines()
                .filter(|line| line.contains("pool refresh"))
                .count(),
            1,
            "{log}"
        );
        let calls = forge_calls(&site);
        assert!(calls.find("enqueuePullRequest").unwrap() < calls.find("variable list").unwrap());
    }
}

#[test]
fn a_vote_fetched_from_the_writer_counts_in_the_queue_and_keeper_reader() {
    use pg_worker_core::run::chain_record;
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    let mut site = Site::new();
    let head = site.pull(
        1,
        &format!("Plan-Item-Part: {ITEM}\nWriter: claude-sonnet-5-6"),
    );
    let state = site.home().join(".local/state/plangraph");
    let run = "run-writer";
    let base = "b".repeat(40);
    write(
        site.home(),
        ".local/state/plangraph/runs/run-writer/record.json",
        &json!({
            "run_id":run,"host":"fixture-origin","role":"implement","origin_receipt":true,
            "status":"completed","final_head":head
        })
        .to_string(),
    );
    chain_record::import(
        &state,
        run,
        "fixture-origin",
        "vote.json",
        &json!({
            "schema":1,"batch_id":run,"writer_run_id":run,"repository":"fleet/plangraph",
            "items":[{"key":ITEM,"revision":"r1"}],"time":"2026-12-26T12:00:00Z","attempt":1,
            "state":"accepted","head":head,"basis":{"head":head,"base":base,"diff_base":base},
            "writer_families":["anthropic"],
            "seats":[{"computer":"fixture-reader","run_id":"run-reader","served_family":"openai",
                    "served_model":"gpt-6.2-sol","from":base,"through":head,"verdict":"ACCEPT",
                    "high":0,"med":0,"low":0,"guarded_paths":""}],
            "waiting":[],"witnesses":{"run-reader":"witnessed"}
        }),
        false,
    )
    .unwrap();

    site.publish("success", 1);
    let missing_seat = site.tick();
    assert_eq!(
        refusals(&missing_seat, 1),
        json!(["no-vote"]),
        "{missing_seat}"
    );
    assert!(site.enqueued().is_empty(), "{missing_seat}");

    let review = json!({
        "run_id":"run-reader","host":"fixture-reader","role":"review","status":"completed","exit_code":0,
        "native_writer_run":run,"item_keys":[ITEM],"head_sha":head,"completion":{"head_sha":head,"finish_reason":"stop"},
        "chosen_leg":{"id":"fixture-leg"},
        "witness_kind":"native_harness","served_model":"gpt-6.2-sol","served_family":"openai",
        "attempts":[{"status":"completed","served_model":"gpt-6.2-sol","witness_kind":"native_harness"}],
        "stdout_tail":"TEST-GAMING: no - searched fixture: 0 hits\nVERDICT: ACCEPT"
    });
    let mirror = site.home().join("review-mirror");
    write(
        &mirror,
        "fixture-reader/run-reader/record.json",
        &review.to_string(),
    );
    pg_worker_core::run::record_io::atomic_write_private(
        &site.home().join(".local/share/plangraph/keeper.json"),
        json!({"spawner_records_dir":mirror}).to_string().as_bytes(),
    )
    .unwrap();
    let before = site.tick();
    assert!(
        refusals(&before, 1)
            .as_array()
            .unwrap()
            .contains(&json!("missing-handover")),
        "{before}"
    );
    assert!(site.enqueued().is_empty(), "{before}");
    chain_record::import(
        &state,
        run,
        "fixture-origin",
        "landing.json",
        &json!({
            "schema":1,"batch_id":run,"writer_run_id":run,"repository":"fleet/plangraph",
            "items":[{"key":ITEM,"revision":"r1"}],"time":"2026-12-26T12:00:00Z","attempt":1,
            "state":"handed over","reviewed_head":head,"number":1,
            "ci":{"run":17,"attempt":1},"since":"2026-12-26T12:00:00Z"
        }),
        false,
    )
    .unwrap();
    site.answer(
        "queue-after-enqueue.json",
        &json!({"data":{"repository":{"mergeQueue":{"entries":{
            "pageInfo":{"hasNextPage":false},
            "nodes":[{"position":1,"headCommit":null,"pullRequest":{"number":1,"headRefOid":head}}]
        }}}}}),
    );
    let result = site.tick();
    assert_eq!(refusals(&result, 1), json!([]), "{result}");
    assert_eq!(result["pulls"][0]["in_queue"], true, "{result}");
    assert!(site.enqueued().contains(&format!("head={head}")));

    write(
        site.home(),
        ".local/state/plangraph/runs/run-reader/record.json",
        &review.to_string(),
    );

    let python = site::test_python::command();
    let mut keeper = Command::new(site::test_python::cargo_binary("plangraph").unwrap());
    keeper.env_clear();
    site::test_python::copy_command_env(&python, &mut keeper);
    let mut keeper = keeper
        .env("PG_SPAWND_PYTHON", python.get_program())
        .env("HOME", site.home())
        .args(["keeper-policy", "review-vote"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(
        keeper.stdin.take().unwrap(),
        "{}",
        json!({
            "runs_dir":state.join("runs"),"runs":["run-reader"],"key":ITEM,"head":head
        })
    )
    .unwrap();
    let output = keeper.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let answer: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(answer[0]["run_id"], "run-reader", "{answer}");
}
