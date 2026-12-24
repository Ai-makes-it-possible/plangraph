// The feeder start budget, driven through the installed Keeper routes on one journal.

include!("feeder_backoff/journal.rs");

#[test]
fn feeder_backoff_shared_budget_survives_reopen() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_shared_budget_survives_reopen") else {
        return;
    };
    let keeper = Journal::new(&py);
    let one = keeper.claim("demo:ONE", "alpha");
    let first = keeper.reserve("alpha", "a1", &[("demo:ONE", one)]);
    assert_eq!(first["granted"], true, "{first}");
    let replay = keeper.reserve("alpha", "a1", &[("demo:ONE", one)]);
    assert_eq!((&replay["granted"], &replay["replay"]), (&json!(true), &json!(true)));
    assert_eq!(keeper.count("feeder_reserved"), 1);
    let dispatch = json!({"op":"dispatch","attempt":"a1","status":"s1",
        "members":members_json(&[("demo:ONE", one)])});
    assert_eq!(keeper.post("alpha", dispatch.clone()).unwrap()["dispatch"], true);
    assert_eq!(keeper.post("alpha", dispatch).unwrap()["dispatch"], false);
    assert_eq!(keeper.count("feeder_dispatched"), 1);
    assert_eq!(keeper.view("demo:ONE")["reason"], "feeder_attempt_unresolved");
    keeper.settle("alpha", "a1", "demo:ONE", "success");
    keeper.release_claim("demo:ONE");

    // A busy host's refusal uses no start of the hour.
    keeper.at(60);
    keeper.start("beta", "busy", "demo:ONE", "capacity");
    keeper.at(120);
    keeper.start("beta", "b1", "demo:ONE", "success");

    keeper.reopen();
    keeper.at(180);
    let one = keeper.claim("demo:ONE", "alpha");
    let two = keeper.claim("demo:TWO", "alpha");
    let refused = keeper.reserve("alpha", "a2", &[("demo:TWO", two), ("demo:ONE", one)]);
    assert_eq!(refused["granted"], false, "{refused}");
    assert_eq!(refused["refusals"].as_array().unwrap().len(), 1, "{refused}");
    assert_eq!(refused["refusals"][0]["item_key"], "demo:ONE");
    assert_eq!(refused["refusals"][0]["reason"], "feeder_hour_limit");
    assert_eq!(refused["refusals"][0]["next_eligible"], stamp(3600));
    assert_eq!(keeper.count("feeder_reserved"), 3, "all or none");

    // The window is half open: the first start leaves it after exactly one hour.
    keeper.at(3599);
    assert_eq!(keeper.reserve("alpha", "a3", &[("demo:ONE", one)])["granted"], false);
    keeper.at(3600);
    assert_eq!(keeper.reserve("alpha", "a3", &[("demo:ONE", one)])["granted"], true);
}

/// Failures delay, stop once with one incident, and only authority or new input releases.
#[test]
fn feeder_backoff_settlement_stops_once_and_releases_by_authority() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_settlement_stops_once_and_releases_by_authority")
    else {
        return;
    };
    let keeper = Journal::new(&py);
    keeper.start("alpha", "f1", "demo:ONE", "failure");
    assert_eq!(keeper.view("demo:ONE")["reason"], "feeder_retry_delay");
    assert_eq!(keeper.view("demo:ONE")["next_eligible"], stamp(600));
    keeper.at(600);
    keeper.start("beta", "f2", "demo:ONE", "failure");
    // The second delay ends at 2400 s; the hour limit holds longer and is named.
    assert_eq!(keeper.view("demo:ONE")["reason"], "feeder_hour_limit");
    assert_eq!(keeper.view("demo:ONE")["next_eligible"], stamp(3600));
    assert_eq!(keeper.count("incident_appended"), 0);
    keeper.at(3600);
    let settled = keeper.start("alpha", "f3", "demo:ONE", "failure");
    assert_eq!(settled["stopped"], true, "{settled}");
    assert_eq!(keeper.view("demo:ONE")["reason"], "feeder_stopped");
    let replay = keeper.settle("alpha", "f3", "demo:ONE", "success");
    assert_eq!((&replay["replay"], &replay["disposition"]), (&json!(true), &json!("failure")));
    assert_eq!(
        (keeper.count("feeder_stopped"), keeper.count("incident_appended")),
        (1, 1)
    );
    let incident = keeper.sql("SELECT payload FROM events WHERE type='incident_appended'", &[]);
    let text = incident[0]["payload"].as_str().unwrap();
    for part in ["demo:ONE", "alpha", "fixture refusal"] {
        assert!(text.contains(part), "{text}");
    }

    let release = json!({"op":"release","key":"demo:ONE","stop":"f3","reference":"D-0001"});
    let denied = keeper.post("alpha", release.clone()).unwrap_err();
    assert!(denied.starts_with("forbidden"), "{denied}");
    keeper.post("router", release).unwrap();
    let view = keeper.view("demo:ONE");
    assert_eq!((&view["streak"], &view["count"]), (&json!(0), &json!(2)), "{view}");
    assert_eq!(view["reason"], "feeder_hour_limit");

    // A changed definition starts a new streak; a late result of the old input cannot stop it.
    keeper.at(10_000);
    for (at, attempt) in [(10_000, "t1"), (13_600, "t2")] {
        keeper.at(at);
        keeper.start("alpha", attempt, "demo:TWO", "failure");
    }
    keeper.at(20_000);
    let epoch = keeper.claim("demo:TWO", "alpha");
    assert_eq!(keeper.reserve("alpha", "late", &[("demo:TWO", epoch)])["granted"], true);
    keeper.sql("UPDATE items SET title='repaired' WHERE key='demo:TWO'", &[]);
    let late = keeper.settle("alpha", "late", "demo:TWO", "failure");
    assert_eq!(late["stopped"], false, "{late}");
    assert_eq!(keeper.view("demo:TWO")["streak"], 0);
    assert_eq!(keeper.count("incident_appended"), 1);

    // A repaired spec on main releases a stopped item without a hand step.
    for (at, attempt) in [(30_000, "h1"), (33_600, "h2"), (37_200, "h3")] {
        keeper.at(at);
        keeper.start("beta", attempt, "demo:THREE", "failure");
    }
    keeper.at(50_000);
    assert_eq!(keeper.view("demo:THREE")["reason"], "feeder_stopped");
    let spec = keeper.root.path().join("docs/specs");
    std::fs::create_dir_all(&spec).unwrap();
    std::fs::write(spec.join("THREE.md"), "first packet").unwrap();
    git(keeper.root.path(), &["add", "-A"]);
    git(keeper.root.path(), &["commit", "-qm", "spec"]);
    // A packet that did not exist at the failures is not a new revision.
    assert_eq!(keeper.view("demo:THREE")["reason"], "feeder_stopped");
    for (at, attempt) in [(60_000, "s1"), (63_600, "s2"), (67_200, "s3")] {
        keeper.sql("UPDATE items SET title='round two' WHERE key='demo:THREE'", &[]);
        keeper.at(at);
        keeper.start("beta", attempt, "demo:THREE", "failure");
    }
    keeper.at(80_000);
    assert_eq!(keeper.view("demo:THREE")["reason"], "feeder_stopped");
    std::fs::write(spec.join("THREE.md"), "repaired packet").unwrap();
    git(keeper.root.path(), &["commit", "-qam", "repair spec"]);
    assert_eq!(keeper.view("demo:THREE")["eligible"], true);

    // Only the claimant settles; an unresolved dispatch needs proof and a free claim.
    let epoch = keeper.claim("demo:THREE", "alpha");
    assert_eq!(keeper.reserve("alpha", "u1", &[("demo:THREE", epoch)])["granted"], true);
    let other = json!({"op":"settle","attempt":"u1","key":"demo:THREE","outcome":"success"});
    assert!(keeper.post("beta", other).unwrap_err().starts_with("forbidden"));
    let abandoned = json!({"op":"settle","attempt":"u1","key":"demo:THREE",
        "outcome":"capacity","abandoned":true});
    assert!(keeper
        .post("alpha", abandoned.clone())
        .unwrap_err()
        .starts_with("conflict"));
    keeper
        .post(
            "alpha",
            json!({"op":"dispatch","attempt":"u1","status":"s",
                "members":members_json(&[("demo:THREE", epoch)])}),
        )
        .unwrap();
    let release = json!({"op":"release","key":"demo:THREE","attempt":"u1",
        "reference":"D-0002","proof":"run ended on its host"});
    assert!(keeper
        .post("router", release.clone())
        .unwrap_err()
        .starts_with("conflict"));
    keeper.release_claim("demo:THREE");
    let kept = keeper.post("alpha", abandoned).unwrap();
    assert_eq!(kept["settled"], false, "a dispatched run is not abandoned: {kept}");
    keeper.post("router", release).unwrap();
    assert_eq!(keeper.view("demo:THREE")["unresolved"], json!([]));
    let stale = keeper
        .post(
            "alpha",
            json!({"op":"reserve","attempt":"x","host":"alpha",
                "members":members_json(&[("demo:THREE", epoch)])}),
        )
        .unwrap_err();
    assert!(stale.starts_with("epoch_stale") || stale.starts_with("bad_state"), "{stale}");
}

/// The native read agrees with the live evaluator and changes nothing.
#[test]
fn feeder_backoff_inspect_adds_no_keeper_events() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_inspect_adds_no_keeper_events") else {
        return;
    };
    let keeper = Journal::new(&py);
    keeper.start("alpha", "n1", "demo:ONE", "success");
    for (at, attempt) in [(0, "s1"), (3600, "s2"), (7200, "s3")] {
        keeper.at(at);
        keeper.start("beta", attempt, "demo:TWO", "failure");
    }
    keeper.at(7200);
    keeper.start("alpha", "n2", "demo:ONE", "success");
    keeper.start("alpha", "n3", "demo:ONE", "success");
    let state = || {
        (
            keeper.sql("SELECT seq,type,payload FROM events ORDER BY seq", &[]),
            keeper.sql("SELECT * FROM audit_log", &[]),
            keeper.sql("SELECT * FROM items ORDER BY key", &[]),
        )
    };
    let before = state();
    let view = keeper.inspect("beta").unwrap();
    assert_eq!(view["limits"]["starts_per_hour"], 2);
    assert_eq!(view["limits"]["stop_after"], 3);
    assert_eq!(view["limits"]["delay_minutes"], json!([10, 30, 90]));
    assert_eq!(view["items"]["demo:ONE"]["count"], 2, "{view}");
    assert_eq!(view["items"]["demo:ONE"]["reason"], "feeder_hour_limit");
    assert_eq!(view["items"]["demo:TWO"]["reason"], "feeder_stopped");
    assert_eq!(view["items"]["demo:TWO"]["stopped"], "s3");
    assert!(view["items"]["demo:THREE"].is_null(), "no history: {view}");
    assert_eq!(keeper.inspect("outsider").unwrap_err().split(':').next(), Some("forbidden"));
    assert_eq!(state(), before);

    let epoch = keeper.claim("demo:ONE", "beta");
    let live = keeper.reserve("beta", "n4", &[("demo:ONE", epoch)]);
    assert_eq!(live["refusals"][0]["count"], view["items"]["demo:ONE"]["count"]);
    assert_eq!(
        live["refusals"][0]["next_eligible"],
        view["items"]["demo:ONE"]["next_eligible"]
    );
    keeper.sql("UPDATE principals SET active=0 WHERE name='beta'", &[]);
    assert!(keeper.inspect("beta").unwrap_err().starts_with("forbidden"));

    // The journal stays readable: the replay knows every feeder record type.
    let events = py.module("plangraph.keeper.events").unwrap();
    let conn = keeper.store.borrow().attr("conn").unwrap();
    let all = events.method("read_events", &[&conn]).unwrap();
    let unknown = py.module("builtins").unwrap().method("list", &[]).unwrap();
    events
        .attr("fold")
        .unwrap()
        .call(&[&all], &[("unknown", &unknown)])
        .unwrap();
    assert_eq!(unknown.decode_json::<Value>().unwrap(), json!([]));
}

/// One attempt is one roster and one grant, and abandonment or release need their evidence.
#[test]
fn feeder_backoff_grants_and_settlements_need_their_whole_evidence() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_grants_and_settlements_need_their_whole_evidence")
    else {
        return;
    };
    let keeper = Journal::new(&py);
    let one = keeper.claim("demo:ONE", "alpha");
    let two = keeper.claim("demo:TWO", "alpha");
    let both = [("demo:ONE", one), ("demo:TWO", two)];
    assert_eq!(keeper.reserve("alpha", "r1", &both)["granted"], true);
    for part in &both {
        let refused = keeper.dispatch("alpha", "r1", &[*part]).unwrap_err();
        assert!(refused.starts_with("not_found"), "{refused}");
    }
    let three = keeper.claim("demo:THREE", "alpha");
    let reused = json!({"op":"reserve","attempt":"r1","host":"alpha",
        "members":members_json(&[("demo:THREE", three)])});
    assert!(keeper.post("alpha", reused).unwrap_err().starts_with("conflict"));
    for key in ["demo:ONE", "demo:TWO"] {
        keeper.release_claim(key);
    }
    for (outcome, abandoned, code) in [
        ("success", false, "conflict"),
        ("success", true, "conflict"),
    ] {
        let body = json!({"op":"settle","attempt":"r1","key":"demo:ONE",
            "outcome":outcome,"abandoned":abandoned});
        let refused = keeper.post("alpha", body).unwrap_err();
        assert!(refused.starts_with(code), "{outcome} {abandoned}: {refused}");
    }
    let blank = json!({"op":"release","key":"demo:ONE","attempt":"r1",
        "reference":"D-0003","proof":"  "});
    assert!(keeper.post("router", blank).unwrap_err().starts_with("validation"));
    assert_eq!(keeper.count("feeder_settled"), 0);
    // An abandoned reservation settles as the feeder stored it: either way is accepted.
    for (key, outcome) in [("demo:ONE", "capacity"), ("demo:TWO", "failure")] {
        let body = json!({"op":"settle","attempt":"r1","key":key,
            "outcome":outcome,"abandoned":true});
        assert_eq!(keeper.post("alpha", body).unwrap()["disposition"], outcome);
    }

    // A clock that moved back leaves later reservations outside the window.
    keeper.at(-60);
    assert_eq!(keeper.view("demo:ONE")["count"], 0);
}

/// A third failure raises its incident even when the item was cancelled while it ran.
#[test]
fn feeder_backoff_cancelled_item_still_gets_its_incident() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_cancelled_item_still_gets_its_incident") else {
        return;
    };
    let keeper = Journal::new(&py);
    keeper.start("alpha", "c1", "demo:ONE", "failure");
    keeper.at(3600);
    keeper.start("alpha", "c2", "demo:ONE", "failure");
    keeper.at(7200);
    let epoch = keeper.claim("demo:ONE", "alpha");
    let members = [("demo:ONE", epoch)];
    assert_eq!(keeper.reserve("alpha", "c3", &members)["granted"], true);
    assert_eq!(keeper.dispatch("alpha", "c3", &members).unwrap()["dispatch"], true);
    keeper.sql("UPDATE items SET state='cancelled' WHERE key='demo:ONE'", &[]);
    assert_eq!(keeper.settle("alpha", "c3", "demo:ONE", "failure")["stopped"], true);
    assert_eq!(keeper.count("incident_appended"), 1);
}

/// A batch commits whole or not at all, and a lost session keeps its own error class.
#[test]
fn feeder_backoff_failed_write_rolls_back_and_keeps_its_error() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_failed_write_rolls_back_and_keeps_its_error")
    else {
        return;
    };
    let keeper = Journal::new(&py);
    let one = keeper.claim("demo:ONE", "alpha");
    let two = keeper.claim("demo:TWO", "alpha");
    let batch = json!({"op":"reserve","attempt":"w1","host":"alpha",
        "members":members_json(&[("demo:ONE", one), ("demo:TWO", two)])});
    keeper.sql(
        "CREATE TRIGGER full BEFORE INSERT ON events WHEN NEW.key='demo:TWO' \
         BEGIN SELECT RAISE(ABORT,'disk full'); END",
        &[],
    );
    keeper.post("alpha", batch.clone()).unwrap_err();
    assert_eq!(keeper.count("feeder_reserved"), 0, "no partial batch");
    keeper.sql("DROP TRIGGER full", &[]);

    let lost = py
        .module("plangraph.keeper.errors")
        .unwrap()
        .attr("ConnectionLost")
        .unwrap()
        .call(&[], &[])
        .unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    for method in ["_write", "_append"] {
        let failing = mock.call(&[], &[("side_effect", &lost)]).unwrap();
        keeper.store.borrow().set(method, &failing).unwrap();
        let error = keeper.post("alpha", batch.clone()).unwrap_err();
        assert!(error.starts_with("ConnectionLost"), "{method}: {error}");
        keeper.reopen();
    }
    assert_eq!(keeper.post("alpha", batch).unwrap()["granted"], true);
}

/// A dotted ID has a spec packet, and an unreadable main is no answer about any packet.
#[test]
fn feeder_backoff_spec_packet_reads_dotted_ids_and_fails_closed() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_spec_packet_reads_dotted_ids_and_fails_closed")
    else {
        return;
    };
    let keeper = Journal::new(&py);
    keeper.sql(
        "INSERT INTO items(key,project,title,description,done_criteria,state,epoch) \
         VALUES('demo:A.1','demo','dotted','work','done','open',0)",
        &[],
    );
    let spec = keeper.root.path().join("docs/specs");
    std::fs::create_dir_all(&spec).unwrap();
    std::fs::write(spec.join("A.1.md"), "first packet").unwrap();
    git(keeper.root.path(), &["add", "-A"]);
    git(keeper.root.path(), &["commit", "-qm", "spec"]);
    for (at, attempt) in [(0, "d1"), (3600, "d2"), (7200, "d3")] {
        keeper.at(at);
        keeper.start("alpha", attempt, "demo:A.1", "failure");
    }
    assert_eq!(keeper.view("demo:A.1")["reason"], "feeder_stopped");
    std::fs::write(spec.join("A.1.md"), "repaired packet").unwrap();
    git(keeper.root.path(), &["commit", "-qam", "repair"]);
    assert_eq!(keeper.view("demo:A.1")["eligible"], true);

    git(keeper.root.path(), &["branch", "-m", "main", "moved"]);
    let held = keeper.view("demo:A.1");
    assert_eq!(held["reason"], "feeder_spec_unavailable", "{held}");
    assert_eq!(held["eligible"], false);
    let epoch = keeper.claim("demo:A.1", "alpha");
    let reserve = json!({"op":"reserve","attempt":"d4","host":"alpha",
        "members":members_json(&[("demo:A.1", epoch)])});
    keeper.post("alpha", reserve).unwrap_err();
    assert_eq!(keeper.count("feeder_reserved"), 3);
}

/// Records are found by their decoded kind and attempt, whatever text the journal also holds.
#[test]
fn feeder_backoff_journal_is_read_by_typed_fields() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_journal_is_read_by_typed_fields") else {
        return;
    };
    let keeper = Journal::new(&py);
    // A keyless grant row of the same ledger type that happens to hold the attempt's text.
    keeper.event("apply_revoked", None, json!({"principal":"feeder_settled-é","project":"demo"}));
    let epoch = keeper.claim("demo:ONE", "alpha");
    let members = [("demo:ONE", epoch)];
    for replay in [false, true] {
        let reply = keeper.reserve("alpha", "feeder_settled-é", &members);
        assert_eq!((&reply["granted"], &reply["replay"]), (&json!(true), &json!(replay)));
    }
    let granted = keeper.dispatch("alpha", "feeder_settled-é", &members).unwrap();
    assert_eq!(granted["dispatch"], true, "{granted}");
    assert_eq!(keeper.count("feeder_reserved"), 1);
    assert_eq!(keeper.count("feeder_settled"), 0);
}

/// A record form of an unreleased head is refused by name, never skipped.
#[test]
fn feeder_backoff_refuses_the_pre_release_record_form() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_refuses_the_pre_release_record_form") else {
        return;
    };
    let keeper = Journal::new(&py);
    let payload = json!({"attempt":"old","epoch":1,"host":"h","input":"x","spec":null});
    keeper.event("feeder_reserved", Some("demo:ONE"), payload);
    let epoch = keeper.claim("demo:ONE", "alpha");
    let reserve = json!({"op":"reserve","attempt":"new","host":"alpha",
        "members":members_json(&[("demo:ONE", epoch)])});
    let refused = keeper.post("alpha", reserve).unwrap_err();
    assert!(refused.contains("feeder_reserved"), "{refused}");
    let unread = keeper.inspect("alpha").unwrap_err();
    assert!(unread.contains("feeder_reserved"), "{unread}");
    assert_eq!(keeper.count("feeder_reserved"), 1, "only the old row");
}

/// The lookup asks for the item's own packet, however large the spec directory is.
#[test]
fn feeder_backoff_spec_lookup_does_not_depend_on_the_directory_size() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_spec_lookup_does_not_depend_on_the_directory_size")
    else {
        return;
    };
    let keeper = Journal::new(&py);
    let spec = keeper.root.path().join("docs/specs");
    std::fs::create_dir_all(&spec).unwrap();
    // More than the 1 MiB a bounded command may print for a listing of the directory.
    for n in 0..5000 {
        std::fs::write(spec.join(format!("OTHER-{n:0>200}.md")), "x").unwrap();
    }
    git(keeper.root.path(), &["add", "-A"]);
    git(keeper.root.path(), &["commit", "-qm", "specs"]);
    keeper.start("alpha", "big", "demo:ONE", "failure");
    assert_eq!(keeper.view("demo:ONE")["streak"], 1);
}

/// One repository that gives no answer holds its own project and no other.
#[test]
fn feeder_backoff_one_unreadable_repository_holds_only_its_project() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_one_unreadable_repository_holds_only_its_project")
    else {
        return;
    };
    let keeper = Journal::new(&py);
    let peer = tempfile::tempdir().unwrap();
    git(peer.path(), &["init", "-qb", "main"]);
    commit(peer.path(), "empty main");
    let repos = json!({"demo":keeper.root.path(),"peer":peer.path()});
    let adapter = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .method("GitAdapter", &[&py.json(&repos).unwrap()])
        .unwrap();
    let ctx = keeper.store.borrow().attr("ctx").unwrap();
    ctx.set("git", &adapter).unwrap();
    keeper.sql(
        "INSERT INTO items(key,project,title,description,done_criteria,state,epoch) \
         VALUES('peer:X','peer','x','work','done','open',0)",
        &[],
    );
    keeper.start("alpha", "p1", "demo:ONE", "failure");
    keeper.start("outsider", "p2", "peer:X", "failure");
    keeper.at(3600);
    git(peer.path(), &["branch", "-m", "main", "moved"]);
    let view = keeper.inspect_all("router").unwrap();
    assert_eq!(view["items"]["demo:ONE"]["eligible"], true, "{view}");
    assert_eq!(view["items"]["peer:X"]["reason"], "feeder_spec_unavailable");
    assert_eq!(view["items"]["peer:X"]["eligible"], false);
}

/// The attempt is selected in the database, so no other record is decoded to find it.
#[test]
fn feeder_backoff_attempt_lookup_reads_only_its_own_rows() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_attempt_lookup_reads_only_its_own_rows") else {
        return;
    };
    let keeper = Journal::new(&py);
    let payload = json!({"attempt":"other","kind":"feeder_reserved","epoch":1}).to_string();
    // Another attempt's record that cannot be decoded: reading it would fail the request.
    keeper.sql(
        "INSERT INTO events(ts,actor,role,key,type,payload,prev_hash,hash) \
         VALUES('no time','alpha','worker','demo:TWO','apply_revoked',?,'','')",
        &[json!(payload)],
    );
    let epoch = keeper.claim("demo:ONE", "alpha");
    let members = [("demo:ONE", epoch)];
    assert_eq!(keeper.reserve("alpha", "mine", &members)["granted"], true);
    let granted = keeper.dispatch("alpha", "mine", &members).unwrap();
    assert_eq!(granted["dispatch"], true, "{granted}");
}

/// One read resolves the ref once, names that commit for every packet file and records it.
#[cfg(unix)]
#[test]
fn feeder_backoff_spec_read_takes_every_path_from_one_commit() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_spec_read_takes_every_path_from_one_commit")
    else {
        return;
    };
    let keeper = Journal::new(&py);
    let tip = git(keeper.root.path(), &["rev-parse", "HEAD"]);
    let bin = tempfile::tempdir().unwrap();
    let inherited = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&inherited)
        .map(|dir| dir.join("git"))
        .find(|file| file.is_file())
        .unwrap();
    // A recording git in front of the real one; only this child process sees it.
    let script = format!(
        "#!/bin/sh\ntee -a \"$(dirname \"$0\")/asked\" | {} \"$@\"\n",
        real.display()
    );
    pg_worker_core::executable_test_support::write_executable(bin.path().join("git"), script);
    let mut path = vec![bin.path().to_path_buf()];
    path.extend(std::env::split_paths(&inherited));
    std::env::set_var("PATH", std::env::join_paths(path).unwrap());
    let epoch = keeper.claim("demo:ONE", "alpha");
    assert_eq!(keeper.reserve("alpha", "c1", &[("demo:ONE", epoch)])["granted"], true);
    std::env::set_var("PATH", inherited);

    let asked = std::fs::read_to_string(bin.path().join("asked")).unwrap();
    let files: Vec<_> = asked.lines().filter(|line| line.contains("docs/specs/")).collect();
    assert_eq!(files.len(), 3, "{asked}");
    assert!(files.iter().all(|line| line.starts_with(&format!("{tip}:"))), "{asked}");
    let stored: Value = serde_json::from_str(
        keeper.sql("SELECT payload FROM events WHERE key='demo:ONE'", &[])[0]["payload"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(stored["commit"], tip.as_str(), "{stored}");
}

/// An unreadable packet changes nothing about what the history already says.
#[test]
fn feeder_backoff_unreadable_spec_shows_the_history_unchanged() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_unreadable_spec_shows_the_history_unchanged")
    else {
        return;
    };
    let keeper = Journal::new(&py);
    let spec = keeper.root.path().join("docs/specs");
    std::fs::create_dir_all(&spec).unwrap();
    std::fs::write(spec.join("ONE.md"), "first packet").unwrap();
    git(keeper.root.path(), &["add", "-A"]);
    git(keeper.root.path(), &["commit", "-qm", "spec"]);
    for (at, attempt) in [(0, "a1"), (3600, "a2"), (7200, "a3")] {
        keeper.at(at);
        keeper.start("alpha", attempt, "demo:ONE", "failure");
    }
    std::fs::write(spec.join("ONE.md"), "repaired packet").unwrap();
    git(keeper.root.path(), &["commit", "-qam", "repair"]);
    keeper.at(20_000);
    keeper.start("alpha", "b1", "demo:ONE", "failure");
    keeper.at(30_000);
    let read = keeper.view("demo:ONE");
    assert_eq!((&read["streak"], &read["stopped"]), (&json!(1), &json!(null)), "{read}");

    git(keeper.root.path(), &["branch", "-m", "main", "moved"]);
    let held = keeper.view("demo:ONE");
    assert_eq!(held["reason"], "feeder_spec_unavailable", "{held}");
    assert_eq!(held["eligible"], false);
    assert_eq!((&held["streak"], &held["stopped"]), (&json!(1), &json!(null)), "{held}");
}

/// A thread the system refuses holds the project; it does not end the Keeper.
#[cfg(target_os = "linux")]
#[test]
fn feeder_backoff_a_refused_thread_holds_the_project() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_a_refused_thread_holds_the_project") else {
        return;
    };
    let keeper = Journal::new(&py);
    keeper.start("alpha", "t1", "demo:ONE", "failure");
    keeper.at(3600);
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: the call writes only the struct passed to it.
    assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NPROC, &mut limit) }, 0);
    let none_left = libc::rlimit {
        rlim_cur: 1,
        ..limit
    };
    // SAFETY: the calls only read the struct; the limit is this child process's own.
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NPROC, &none_left) }, 0);
    let refused = std::thread::Builder::new().spawn(|| ()).is_err();
    // A privileged user is not held to the limit, so there is nothing to observe.
    let held = refused.then(|| keeper.view("demo:ONE"));
    // SAFETY: as above.
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NPROC, &limit) }, 0);
    match held {
        Some(held) => assert_eq!(held["reason"], "feeder_spec_unavailable", "{held}"),
        None => eprintln!("SKIP: this user may start threads past RLIMIT_NPROC"),
    }
}

/// Neither control characters nor a backslash enter the journal as attempt, host or status.
#[test]
fn feeder_backoff_writes_refuse_control_characters() {
    let Some(py) = test_interpreter(module_path!(), "feeder_backoff_writes_refuse_control_characters") else {
        return;
    };
    let keeper = Journal::new(&py);
    let epoch = keeper.claim("demo:ONE", "alpha");
    let members = members_json(&[("demo:ONE", epoch)]);
    for (attempt, host) in [
        ("c1", "al\u{0}pha"),
        ("c\n1", "alpha"),
        // Written as JSON, these hold the text the lookup excludes.
        ("c1", "al\\u0000pha"),
        ("c\\u0000", "alpha"),
    ] {
        let body = json!({"op":"reserve","attempt":attempt,"host":host,"members":members});
        let refused = keeper.post("alpha", body).unwrap_err();
        assert!(refused.starts_with("validation"), "{refused}");
    }
    assert_eq!(keeper.count("feeder_reserved"), 0);
    assert_eq!(keeper.reserve("alpha", "c1", &[("demo:ONE", epoch)])["granted"], true);
    for status in ["st\u{0}", "st\\u0000"] {
        let body = json!({"op":"dispatch","attempt":"c1","status":status,"members":members});
        let refused = keeper.post("alpha", body).unwrap_err();
        assert!(refused.starts_with("validation"), "{refused}");
    }
    assert_eq!(keeper.count("feeder_dispatched"), 0);
}

/// The feeder's transport onto the journal, except that its dispatch request is lost.
struct Stopping<'a, 'py> {
    keeper: &'a Journal<'py>,
    refused: bool,
    /// The state directory whose attempt record can no longer be replaced after the send.
    unwritten: Option<&'a std::path::Path>,
}

/// Put a link in the record's place: it stays readable and every later replacement fails.
#[cfg(unix)]
fn block_replacement(state: &std::path::Path) {
    for entry in std::fs::read_dir(state).unwrap() {
        let record = entry.unwrap().path();
        if record.extension().is_some_and(|kind| kind == "json") {
            let kept = state.join("kept");
            std::fs::rename(&record, &kept).unwrap();
            std::os::unix::fs::symlink(&kept, &record).unwrap();
        }
    }
}

impl crate::feeder::Transport for Stopping<'_, '_> {
    fn call(&self, _verb: &str, body: Option<Value>) -> std::result::Result<Value, String> {
        self.keeper.post("alpha", body.unwrap())
    }

    fn send(
        &self,
        verb: &str,
        body: Option<Value>,
        end: Option<std::time::Instant>,
    ) -> std::result::Result<Value, crate::feeder::CallError> {
        let dispatch = body.as_ref().is_some_and(|body| body["op"] == "dispatch");
        if dispatch {
            #[cfg(unix)]
            if let Some(state) = self.unwritten {
                block_replacement(state);
            }
            // The answer arrives at the launch cutoff, when the launch gave one.
            if let Some(end) = end {
                std::thread::sleep(end.saturating_duration_since(std::time::Instant::now()));
            }
        }
        let (sent, error) = match (dispatch, self.refused) {
            (true, true) => (true, "item_refused:epoch_stale".to_owned()),
            (true, false) => (false, "keeper token file unreadable".to_owned()),
            (false, _) => match self.call(verb, body) {
                Ok(reply) => return Ok(reply),
                Err(error) => (true, error),
            },
        };
        Err(crate::feeder::CallError {
            sent,
            fault: !sent,
            error,
        })
    }
}

/// The incident of the stop that a third start raises when its dispatch never ran.
fn stop_incident(keeper: &Journal, refused: bool, unwritten: bool) -> String {
    for (at, attempt) in [(0, "f1"), (3600, "f2")] {
        keeper.at(at);
        keeper.start("alpha", attempt, "demo:ONE", "failure");
    }
    keeper.at(7200);
    let epoch = keeper.claim("demo:ONE", "alpha");
    let claims = std::collections::BTreeMap::from([("demo:ONE".to_owned(), epoch)]);
    let state = tempfile::tempdir().unwrap();
    let feeder = Stopping {
        keeper,
        refused,
        unwritten: unwritten.then(|| state.path()),
    };
    // A killed feeder is recovered once its claim is gone; a late one settles while it holds it.
    crate::feeder::settle_unstarted(feeder, state.path(), &claims, !refused, || {
        if !refused {
            keeper.release_claim("demo:ONE");
        }
    });
    let incident = keeper.sql("SELECT payload FROM events WHERE type='incident_appended'", &[]);
    assert_eq!(incident.len(), 1, "{incident:?}");
    incident[0]["payload"].as_str().unwrap().to_owned()
}

#[test]
fn feeder_backoff_a_local_fault_recovered_after_a_kill_names_its_reason() {
    let name = "feeder_backoff_a_local_fault_recovered_after_a_kill_names_its_reason";
    let Some(py) = test_interpreter(module_path!(), name) else {
        return;
    };
    let text = stop_incident(&Journal::new(&py), false, false);
    let reason = "last reason: start budget dispatch not sent: keeper token file unreadable";
    assert!(text.contains(reason), "{text}");
}

#[test]
fn feeder_backoff_a_refusal_settled_after_the_cutoff_names_its_reason() {
    let name = "feeder_backoff_a_refusal_settled_after_the_cutoff_names_its_reason";
    let Some(py) = test_interpreter(module_path!(), name) else {
        return;
    };
    let text = stop_incident(&Journal::new(&py), true, false);
    let reason = "last reason: start budget dispatch failed: item_refused:epoch_stale";
    assert!(text.contains(reason), "{text}");
}

#[cfg(unix)]
#[test]
fn feeder_backoff_an_unwritten_refusal_stays_a_failure_past_the_cutoff() {
    let name = "feeder_backoff_an_unwritten_refusal_stays_a_failure_past_the_cutoff";
    let Some(py) = test_interpreter(module_path!(), name) else {
        return;
    };
    let keeper = Journal::new(&py);
    let text = stop_incident(&keeper, true, true);
    let refusal = "start budget dispatch failed: item_refused:epoch_stale";
    assert!(text.contains(&format!("last reason: {refusal}")), "{text}");
    let settled = keeper.sql(
        "SELECT payload FROM events WHERE payload LIKE '%feeder_settled%' \
         ORDER BY rowid DESC LIMIT 1",
        &[],
    );
    let last: Value = serde_json::from_str(settled[0]["payload"].as_str().unwrap()).unwrap();
    assert_eq!(
        (&last["outcome"], &last["reason"]),
        (&json!("failure"), &json!(refusal)),
        "{last}"
    );
}
