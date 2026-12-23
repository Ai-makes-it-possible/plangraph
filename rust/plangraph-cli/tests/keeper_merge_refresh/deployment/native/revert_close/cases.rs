//! What a taken-back close changes, and what it refuses.
use super::*;

#[test]
fn every_close_kind_goes_back_to_open_and_blocks_its_dependants() {
    let Some(mut fixture) = Fixture::new() else {
        return;
    };
    fixture.close_all();
    assert!(fixture.ready_keys().contains(&"demo:NEXT".to_owned()));
    fixture.assert_verified();
    for (index, key) in KINDS.into_iter().enumerate() {
        let epoch = fixture.show(key)["epoch"].as_i64().unwrap();
        let close_seq = fixture.scalar(&format!(
            "SELECT MAX(seq) FROM events WHERE key='{key}' AND type IN
             ('review_passed','closed_on_decision','answered')"
        ));
        let history = fixture.scalar(&format!("SELECT count(*) FROM events WHERE key='{key}'"));
        let reply = fixture.reverted(key);
        assert_eq!(
            reply,
            json!({"key":key,"state":"open","epoch":epoch + 1,"close_seq":close_seq,
                   "decision_id":"D-44","already":false})
        );
        let item = fixture.show(key);
        assert_eq!(item["state"], "open", "{item}");
        assert_eq!(item["epoch"], epoch + 1, "{item}");
        assert_eq!(item["round"], 0, "{item}");
        for field in ["claimed_by", "lease_until", "reviewer", "delegate"] {
            assert!(item[field].is_null(), "{field}: {item}");
        }
        let payload: Value = serde_json::from_str(
            fixture
                .keeper
                .db
                .query_one(
                    "SELECT payload::text FROM events WHERE key=$1 AND type='close_reverted'",
                    &[&key],
                )
                .unwrap()
                .get(0),
        )
        .unwrap();
        assert_eq!(payload["close_seq"], close_seq);
        assert_eq!(payload["reason"], "only the spec landed");
        assert_eq!(payload["decision_id"], "D-44");
        assert_eq!(payload["principal"], "router");
        assert!(
            fixture.scalar(&format!("SELECT count(*) FROM events WHERE key='{key}'")) > history
        );
        assert!(!fixture.ready_keys().contains(&"demo:NEXT".to_owned()));
        assert!(fixture.keeper.get("/v1/blocked?fmt=json")["demo:NEXT"]
            .as_array()
            .unwrap()
            .contains(&json!(key)));
        assert_eq!(fixture.done_count(), 3 - index);
        let waves = fixture.keeper.get("/v1/waves?fmt=json").to_string();
        assert!(waves.contains(key), "{waves}");
        fixture.assert_verified();
    }
}

#[test]
fn a_repeat_writes_nothing_and_a_new_close_locks_the_key_again() {
    let Some(mut fixture) = Fixture::new() else {
        return;
    };
    let key = "demo:REVIEWED";
    fixture.close_by_review();
    let first = fixture.reverted(key);
    let written = fixture.rows_written();
    let repeat = fixture.reverted(key);
    assert_eq!(repeat, json!({"key":key,"state":"open","already":true}));
    assert_eq!(fixture.rows_written(), written);

    // Evidence of the closed epoch does not count for the next close.
    let epoch = fixture.claim(key);
    assert_eq!(epoch.as_i64(), first["epoch"].as_i64().map(|old| old + 1));
    let (status, refusal) = fixture.keeper.request(
        "POST",
        "/v1/submit",
        Some(&fixture.writer),
        json!({"key":key,"epoch":epoch}),
    );
    assert_ne!(status, 200, "{refusal}");
    assert_eq!(refusal["error"], "evidence_missing", "{refusal}");
    fixture.call(
        &fixture.writer,
        "/v1/release",
        json!({"key":key,"epoch":epoch}),
    );
    fixture.close_by_review();
    let (status, refusal) = fixture.keeper.request(
        "POST",
        "/v1/claim",
        Some(&fixture.writer),
        json!({"key":key}),
    );
    assert_eq!(refusal["error"], "locked", "{status}: {refusal}");
    let insert = fixture.keeper.db.execute(
        "INSERT INTO events(seq,ts,actor,role,model,key,type,payload,prev_hash,hash)
         SELECT (SELECT MAX(seq)+1 FROM events),ts,actor,role,model,key,'note_added',payload,
         prev_hash,hash||'x' FROM events WHERE key=$1 ORDER BY seq DESC LIMIT 1",
        &[&key],
    );
    let error = format!("{:?}", insert.unwrap_err());
    assert!(error.contains("key is locked"), "{error}");

    let second = fixture.reverted(key);
    assert!(second["close_seq"].as_i64() > first["close_seq"].as_i64());
    fixture.assert_verified();
}

#[test]
fn refusals_name_the_state_and_write_nothing() {
    let Some(mut fixture) = Fixture::new() else {
        return;
    };
    fixture.close_by_answer();
    fixture.keeper.post(
        "/v1/cancel",
        json!({"key":"demo:DECIDE","reason":"fixture cancellation"}),
    );
    let written = fixture.scalar("SELECT count(*) FROM events");
    let long = "r".repeat(501);
    for (key, decision, reason, code, text) in [
        (
            "demo:REVIEWED",
            "D-44",
            "why",
            "bad_state",
            "is open, not done",
        ),
        (
            "demo:DECIDE",
            "D-44",
            "why",
            "bad_state",
            "is cancelled, not done",
        ),
        ("demo:NOPE", "D-44", "why", "not_found", "demo:NOPE"),
        ("demo:ASK", "D-44", " ", "validation", "reason"),
        ("demo:ASK", "D-44", long.as_str(), "validation", "500"),
        ("demo:ASK", "D-999", "why", "evidence_unverified", "D-999"),
        ("demo:ASK", "X-1", "why", "validation", "D-NNN"),
    ] {
        let (status, refusal) = fixture.keeper.request(
            "POST",
            "/v1/revert_close",
            Some(&fixture.keeper.router),
            json!({"key":key,"decision_id":decision,"reason":reason}),
        );
        assert_ne!(status, 200, "{key}: {refusal}");
        assert_eq!(refusal["error"], code, "{key}: {refusal}");
        assert!(refusal["msg"].as_str().unwrap().contains(text), "{refusal}");
    }
    let (status, refusal) = fixture.keeper.request(
        "POST",
        "/v1/revert_close",
        Some(&fixture.writer),
        json!({"key":"demo:ASK","decision_id":"D-44","reason":"why"}),
    );
    assert_eq!(
        (status, refusal["error"].as_str()),
        (403, Some("forbidden"))
    );
    assert_eq!(fixture.scalar("SELECT count(*) FROM events"), written);
    assert_eq!(fixture.state("demo:ASK"), "done");
    let (status, reply) = fixture.revert("demo:ASK", &"r".repeat(500));
    assert_eq!(status, 200, "{reply}");
}

#[test]
fn old_commits_do_not_close_a_reverted_item_again() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let key = "demo:MERGED";
    let report = fixture.named_merge_close();
    assert_eq!(report["rows"][0]["action"], "closed", "{report}");
    fixture.reverted(key);
    // The merged-work hint still guards the claim; its audited override opens the item for work.
    let claim = |body: Value| {
        fixture
            .keeper
            .request("POST", "/v1/claim", Some(&fixture.writer), body)
    };
    let (status, refusal) = claim(json!({"key":key}));
    assert!(
        refusal.to_string().contains("force_stale"),
        "{status}: {refusal}"
    );
    let (status, claimed) = claim(json!({"key":key,"force_stale":"redo the false close"}));
    assert_eq!(status, 200, "{claimed}");
    fixture.call(
        &fixture.writer,
        "/v1/release",
        json!({"key":key,"epoch":claimed["epoch"]}),
    );

    let report = fixture.named_merge_close();
    assert_eq!(report["rows"][0]["action"], "refused", "{report}");
    assert!(report.to_string().contains("close_reverted"), "{report}");
    let report = fixture.automatic_close();
    assert!(report.to_string().contains("close_reverted"), "{report}");
    assert_eq!(fixture.state(key), "open");

    // A GO row written after the reversal names the old head.
    let decisions = fixture.source.join("DECISIONS.md");
    let mut rows = fs::read_to_string(&decisions).unwrap();
    rows.push_str(&format!(
        "| D-99 | operator | GO #1 GO-HEAD {} |\n",
        fixture.delivery
    ));
    fs::write(&decisions, rows).unwrap();
    git(
        &fixture.source,
        &["commit", "-qam", "grant after the reversal"],
    );
    let report = fixture.named_merge_close();
    assert_eq!(report["rows"][0]["action"], "closed", "{report}");

    // After the next reversal that row is old, and only a newer landing closes the item.
    fixture.reverted(key);
    let report = fixture.automatic_close();
    assert_eq!(fixture.state(key), "open", "{report}");
    thread::sleep(Duration::from_millis(1100));
    merge_work(&fixture.source, 2);
    let report = fixture.automatic_close();
    assert_eq!(fixture.state(key), "done", "{report}");
    fixture.assert_verified();
}

#[test]
fn a_list_goes_on_after_a_refused_line() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    fixture.close_by_decision();
    fixture.close_by_answer();
    let list = fixture.keeper.root.path().join("list.tsv");
    fs::write(
        &list,
        "demo:DECIDE\tD-44\tonly the spec landed\n\
         demo:NEXT\tD-44\tnever closed\n\n\
         demo:ASK\tD-44\tonly the spec landed\n",
    )
    .unwrap();
    let list = list.to_str().unwrap();
    for word in ["reverted", "already open"] {
        let output = fixture.cli("router", &["revert-close", "--from", list]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let lines: Vec<_> = stdout
            .lines()
            .map(|line| {
                let mut fields = line.split('\t');
                (fields.next().unwrap(), fields.next().unwrap())
            })
            .collect();
        assert_eq!(
            lines,
            [
                ("demo:DECIDE", word),
                ("demo:NEXT", "refused"),
                ("demo:ASK", word)
            ],
            "{stdout}"
        );
        assert!(stdout.contains("is open, not done"), "{stdout}");
    }

    let single = |role: &str, key: &str| {
        fixture.cli(role, &["revert-close", key, "D-44", "--reason", "why"])
    };
    let output = single("router", "demo:NEXT");
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("is open, not done"),
        "{output:?}"
    );
    let output = single("l1", "demo:NEXT");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("router_profile_required"),
        "{output:?}"
    );
    fixture.close_by_review();
    let output = single("router", "demo:REVIEWED");
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("\"state\":\"open\""));
}

#[test]
fn a_program_without_the_hooks_keeps_running_and_leaves_the_item_open() {
    let Some(mut fixture) = Fixture::new() else {
        return;
    };
    let report = fixture.named_merge_close();
    assert_eq!(report["rows"][0]["action"], "closed", "{report}");
    fixture.close_by_decision();
    let key = "demo:MERGED";
    fixture.reverted(key);
    fixture.reverted("demo:DECIDE");
    fixture.keeper.stop();
    let python = test_python::command();
    let mut command = Command::new(python.get_program());
    fixture.keeper.python_env(&mut command);
    command
        .args(["-m", "plangraph.keeper.daemon", "--config"])
        .arg(&fixture.keeper.config);
    fixture.keeper.spawn(command);

    let report = fixture.automatic_close();
    assert_eq!(fixture.state(key), "open", "{report}");
    assert!(report.to_string().contains("locked"), "{report}");
    for body in [
        json!({"key":"demo:DECIDE"}),
        json!({"key":key,"force_stale":"fixture: get past the merged-work hint"}),
    ] {
        let (status, refusal) =
            fixture
                .keeper
                .request("POST", "/v1/claim", Some(&fixture.writer), body);
        assert_eq!(refusal["error"], "locked", "{status}: {refusal}");
    }
    assert!(fixture.ready_keys().contains(&"demo:DECIDE".to_owned()));
    fixture.keeper.get("/v1/health");

    let mut command = Command::new(python.get_program());
    fixture.keeper.python_env(&mut command);
    let output = command
        .args(["-m", "plangraph.keeper.cli", "--config"])
        .arg(&fixture.keeper.config)
        .args(["admin", "verify"])
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!output.status.success(), "{text}");
    assert!(text.contains("unknown_event_type"), "{text}");
    assert!(!text.contains("Traceback"), "{text}");
}
