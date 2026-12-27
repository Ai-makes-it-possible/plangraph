use super::*;
use crate::feeder::adapters::Keeper;
use crate::feeder::start_disk::mounted_sample;

#[test]
fn a_spawner_row_holding_the_whole_card_is_split_into_its_keys() {
    let data = json!({"runs":[{
        "run_id":"fleet-run", "host":"dell", "status":"running", "role":"implement",
        "run_kind":"fleet-session", "item_key":"lane/one plangraph:ALPHA-1, plangraph:BETA-1",
    }]});
    let ready = json!({"items":[
        {"key":"plangraph:ALPHA-1","files":["src/a.rs"]},
        {"key":"plangraph:NEW-1","files":["src/n.rs"]},
        {"key":"plangraph:BETA-2","files":["src/b.rs"]},
    ]});
    let runs = decode_runs(&data, &ready, &json!({"items":[]}), &[]).unwrap();
    let run = &runs[0];
    assert!(run.holds("plangraph:ALPHA-1") && run.holds("plangraph:BETA-1"));
    assert_eq!(run.files, ["src/a.rs"]);
    assert_eq!(
        pick(&ready, &runs, &Policy::default()).unwrap().key,
        "plangraph:NEW-1"
    );
}

fn working_lane(home: &Path, card: &str) -> String {
    let env = Env::new();
    let sessions = lanes::sessions_dir(home, &env);
    let job = lanes::jobs_dir(home, &env).join("fixture-job");
    fs::create_dir_all(&sessions).unwrap();
    fs::create_dir_all(&job).unwrap();
    fs::write(job.join("state.json"), r#"{"state":"working"}"#).unwrap();
    let run_id = "run-fixture";
    let record = json!({"name":"writer","session_name":"writer-fixture",
        "host":"dell","run_id":run_id,"job_id":"fixture-job","card":card});
    fs::write(sessions.join("writer-fixture.json"), record.to_string()).unwrap();
    run_id.into()
}

#[test]
fn hand_lanes_count_as_host_writers_and_every_key_of_their_card_is_held() {
    let fixture = tempfile::tempdir().unwrap();
    let id = working_lane(
        fixture.path(),
        "lane/one plangraph:ALPHA-1, plangraph:BETA-1",
    );
    let ready = json!({"items":[
        {"key":"plangraph:ALPHA-1","priority":10},
        {"key":"plangraph:BETA-1","priority":9},
        {"key":"plangraph:OTHER-1","priority":8},
    ]});
    let mut data = json!({"runs":[]});
    merge_hand_lanes(&mut data, fixture.path(), &Env::new(), Default::default()).unwrap();
    let runs = decode_runs(&data, &ready, &json!({"items":[]}), &[]).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].run_id, id);
    assert_eq!(
        pick(&ready, &runs, &Policy::default()).unwrap().key,
        "plangraph:OTHER-1"
    );
    let policy = Policy::default();
    let sample: HostFacts = serde_json::from_value(json!({
        "host":"dell","free_ram_bytes":16000000000u64,"free_disk_bytes":20000000000u64,
        "quota_remaining_percent":70,"observed_at":1000
    }))
    .unwrap();
    let apply = |sample| apply_facts(sample, &runs, &policy, 1001, false, None, None).unwrap();
    let local = apply(sample.clone());
    assert_eq!(local.running_writers, 1);
    assert_eq!(local.free_ram_bytes, 12_000_000_000);
    assert_eq!(
        apply(HostFacts {
            host: "coding".into(),
            ..sample
        })
        .running_writers,
        0
    );
}

#[test]
fn a_session_both_listed_by_the_spawner_and_recorded_is_counted_once() {
    let fixture = tempfile::tempdir().unwrap();
    let id = working_lane(
        fixture.path(),
        "lane/one plangraph:ALPHA-1, plangraph:BETA-1",
    );
    let mut data = json!({"runs":[{
        "run_id":id,"host":"dell","status":"running","role":"implement",
        "item_key":"lane/one plangraph:ALPHA-1, plangraph:BETA-1",
    }]});
    merge_hand_lanes(&mut data, fixture.path(), &Env::new(), Default::default()).unwrap();
    let empty = json!({"items":[]});
    let runs = decode_runs(&data, &empty, &empty, &[]).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].run_id, id);
    assert!(runs[0].holds("plangraph:ALPHA-1") && runs[0].holds("plangraph:BETA-1"));
}

/// The batch's complete file scope holds with or without its spawner listing.
#[test]
fn admitted_fleet_scope_uses_all_members_even_when_the_label_is_incomplete() {
    let fixture = tempfile::tempdir().unwrap();
    let env = Env::new();
    let keys = ["plangraph:ALPHA-1", "plangraph:BETA-1", "plangraph:GAMMA-1"];
    let ready = json!({"items":[
        {"key":"plangraph:COLLISION-1","priority":10,"files":["src/c.rs"]},
        {"key":"plangraph:OTHER-1","priority":9,"files":["src/d.rs"]},
    ]});
    let snapshot = json!({"in_progress":[
        {"key":keys[0],"files":["src/a.rs"]},
        {"key":keys[1],"files":["src/b.rs"]},
        {"key":keys[2],"files":["src/c.rs"]},
    ]});
    for card in ["lane/one", "lane/one plangraph:ALPHA-1"] {
        let id = working_lane(fixture.path(), card);
        let session = lanes::sessions_dir(fixture.path(), &env).join("writer-fixture.json");
        let mut record = read_json(&session).unwrap();
        record["name"] = json!("fixture-review");
        record["batch_admitted"] = json!(true);
        record["item_keys"] = json!(keys);
        fs::write(session, record.to_string()).unwrap();

        let run = json!({"run_id":id,"host":"dell","status":"running","role":"implement",
            "run_kind":"fleet-session","item_key":card,"item_keys":keys,"admitted_base":"fixture-base"});
        let mut compact_run = run.clone();
        compact_run.as_object_mut().unwrap().remove("admitted_base");
        compact_run["item_key"] = json!("plangraph:LABEL-1");
        compact_run["item_keys"] = json!([keys[0]]);
        compact_run["role"] = json!("review");
        for rows in [vec![run], vec![compact_run], vec![]] {
            let mut data = json!({"runs":rows});
            merge_hand_lanes(&mut data, fixture.path(), &env, Default::default()).unwrap();
            let runs = decode_runs(&data, &ready, &snapshot, &[]).unwrap();
            assert_eq!(runs.len(), 1, "{card}");
            assert_eq!(runs.iter().filter(|run| run.writer()).count(), 1, "{card}");
            assert!(keys.iter().all(|key| runs[0].holds(key)), "{card}");
            assert!(!runs[0].holds("plangraph:LABEL-1"), "{card}");
            assert_eq!(
                runs[0].files,
                ["src/a.rs", "src/b.rs", "src/c.rs"],
                "{card}"
            );
            assert_eq!(
                pick(&ready, &runs, &Policy::default()).unwrap().key,
                "plangraph:OTHER-1"
            );
        }
    }
}

/// Incomplete quota still carries the same local writer count and RAM accounting.
#[test]
fn a_stale_quota_notice_keeps_the_writers_and_ram_reservation_of_a_fresh_tick() {
    let sample: HostFacts = serde_json::from_value(json!({
        "host":"dell","free_ram_bytes":20000000000u64,
        "free_disk_bytes":20000000000u64,"observed_at":1000
    }))
    .unwrap();
    let runs = [Run {
        run_id: "run-recent".into(),
        started: Some(1200.0),
        host: "dell".into(),
        status: "running".into(),
        ..Run::default()
    }];
    let ready = Ok(Some(json!([{
        "provider":"codex:a","windowKey":"week","timestamp":1500,"remainingPct":70
    }])));
    let finish = |quota| {
        finish_facts(
            sample.clone(),
            &runs,
            &Policy::default(),
            1600,
            false,
            None,
            quota,
        )
        .unwrap()
    };
    let FactsOutcome::Ready(fresh) = finish(ready) else {
        panic!("fresh quota")
    };
    let FactsOutcome::QuotaStale {
        reason,
        facts: stale,
    } = finish(Err(quota::StaleQuota("quota_stale: fixture".into(), None)))
    else {
        panic!("stale quota")
    };
    assert_eq!(reason, "quota_stale: fixture");
    assert_eq!(stale.running_writers, fresh.running_writers);
    assert_eq!(stale.free_ram_bytes, fresh.free_ram_bytes);
    assert_eq!(
        (stale.running_writers, stale.free_ram_bytes),
        (1, 16_000_000_000)
    );
    assert_eq!(fresh.quota_remaining_percent, Some(70.0));
}

#[test]
fn feeder_reads_work_disk_settings_from_its_environment_file() {
    let fixture = tempfile::tempdir().unwrap();
    let mount = fixture.path().join("offline");
    let env_file = fixture.path().join("plangraph.env");
    let snapshot = fixture.path().join("facts.json");
    fs::write(
        &snapshot,
        r#"{"host":"fixture","free_ram_bytes":100,"free_disk_bytes":100,"observed_at":0}"#,
    )
    .unwrap();
    let sample = |percent| {
        fs::write(
            &env_file,
            format!(
                "PLANGRAPH_WORKTREE_MOUNTS={}\nPLANGRAPH_DISK_MIN_FREE_PERCENT={percent}\n",
                mount.display()
            ),
        )
        .unwrap();
        let env = crate::env::load(&env_file, std::iter::empty()).unwrap();
        facts(
            &env,
            fixture.path(),
            serde_json::from_value(read_json(&snapshot).unwrap()).unwrap(),
            &[],
            fixture.path(),
            &Policy::default(),
            None,
            1000,
            false,
            |_, _| panic!("disk failure must precede quota lookup"),
            mounted_sample,
        )
        .expect_err("configured work disk must constrain the host facts")
    };
    assert_eq!(sample("bad"), "disk_low: invalid free percentage");
    let reason = sample("17");
    assert!(reason.starts_with("disk_low: no work mount meets 5 GiB and 17% free"));
    assert!(reason.contains(mount.to_str().unwrap()), "{reason}");
}

#[test]
fn card_identity_and_unknown_scope_only_consume_their_host_slot() {
    let data = json!({"runs":[
        {"run_id":"legacy","host":"coding","role":"implement","status":"running",
         "item_key":null,"card":{"item_key":"plangraph:PATCH-A"}},
        {"run_id":"unknown","host":"dell","role":"implement","status":"running"},
        {"run_id":"explicit","host":"coding","role":"implement","status":"running",
         "item_key":"other:EXPLICIT","card":{"item_key":"plangraph:WRONG"}}
    ]});
    let snapshot = json!({"items":[{"key":"plangraph:PATCH-A",
        "note":"files: [\"src/shared.rs\"]"}]});
    let runs = decode_runs(&data, &json!({"items":[]}), &snapshot, &[]).unwrap();
    assert_eq!(runs[0].item_key, "plangraph:PATCH-A");
    assert_eq!(runs[0].files, ["src/shared.rs"]);
    assert_eq!(runs[2].item_key, "other:EXPLICIT");
    let ready = json!({"items":[{"key":"plangraph:PATCH-B","priority":9},
        {"key":"plangraph:BUILD-A","priority":1}]});
    let p = Policy::default();
    assert_eq!(pick(&ready, &runs, &p).unwrap().key, "plangraph:BUILD-A");
    let f: HostFacts = serde_json::from_value(json!({"host":"dell",
        "free_ram_bytes":12000000000u64,"free_disk_bytes":20000000000u64,
        "quota_remaining_percent":80,"observed_at":1000}))
    .unwrap();
    let local = apply_facts(f.clone(), &runs, &p, 1001, false, None, None).unwrap();
    assert_eq!(local.running_writers, 1);
    assert_eq!(local.free_ram_bytes, 8000000000);
    assert_eq!(admit(&local, &p), Admission::Admit);
    let full = Policy {
        max_writers: BTreeMap::from([("dell".into(), 1)]),
        ..p.clone()
    };
    assert_eq!(
        admit(&local, &full),
        Admission::Refuse("max_writers".into())
    );
    let elsewhere = HostFacts {
        host: "coding".into(),
        ..f
    };
    let remote = apply_facts(elsewhere, &runs, &p, 1001, false, None, None).unwrap();
    assert_eq!(remote.running_writers, 2);
    assert_eq!(admit(&remote, &p), Admission::Admit);
}
#[test]
fn claimed_snapshot_notes_and_queued_associations_restore_scope() {
    let data = json!({"runs":[{"run_id":"run-a","item_key":null,"host":"dell","status":"queued","role":"implement"}]});
    let snapshot = json!({"items":[{"key":"plangraph:PATCH-A","state":"claimed","note":"files: [\"src/shared.rs\"]"}]});
    let receipts =
        vec![json!({"run_id":"run-a","item_key":"plangraph:PATCH-A","files":["src/shared.rs"]})];
    let rs = decode_runs(&data, &json!({"items":[]}), &snapshot, &receipts).unwrap();
    assert_eq!(rs[0].files, ["src/shared.rs"]);
    assert!(rs[0].writer());
    let unknown = decode_runs(&data, &json!({"items":[]}), &snapshot, &[]).unwrap();
    assert!(unknown[0].item_key.is_empty());
    assert!(unknown[0].writer());
    let ready = json!({"items":[{"key":"plangraph:OTHER","note":"files: [\"src/shared.rs\"]"}]});
    assert!(pick(&ready, &rs, &Policy::default()).is_none());
}
#[test]
fn a_batch_run_holds_the_files_and_keys_of_every_member() {
    let data = json!({"runs":[{"run_id":"run-b","item_key":null,"host":"dell","status":"running","role":"implement"}]});
    let snapshot = json!({"items":[
        {"key":"plangraph:ALPHA-1","state":"claimed","note":"files: [\"src/a.rs\"]"},
        {"key":"plangraph:GAMMA-1","state":"claimed","note":"files: [\"src/g.rs\"]"}]});
    let receipts = vec![json!({"run_id":"run-b","item_key":"plangraph:ALPHA-1",
        "item_keys":["plangraph:ALPHA-1","plangraph:GAMMA-1"],"files":["src/a.rs","src/g.rs"]})];
    let runs = decode_runs(&data, &json!({"items":[]}), &snapshot, &receipts).unwrap();
    assert_eq!(
        runs[0].item_keys,
        ["plangraph:ALPHA-1", "plangraph:GAMMA-1"]
    );
    assert_eq!(runs[0].files, ["src/a.rs", "src/g.rs"]);
    let by_card = json!({"runs":[{"run_id":"run-c","item_key":null,"host":"dell","status":"running",
        "role":"implement","card":{"item_key":"plangraph:ALPHA-1","item_keys":["plangraph:ALPHA-1","plangraph:GAMMA-1"]}}]});
    let from_card = decode_runs(&by_card, &json!({"items":[]}), &snapshot, &[]).unwrap();
    assert_eq!(from_card[0].files, ["src/a.rs", "src/g.rs"]);
    // A member's file, and the member itself, are both excluded; unrelated work is not.
    let shares_member_file = json!({"key":"plangraph:DELTA-1","note":"files: [\"src/g.rs\"]"});
    let is_member = json!({"key":"plangraph:GAMMA-1","note":"files: [\"src/other.rs\"]"});
    let free = json!({"key":"plangraph:EPSILON-1","note":"files: [\"src/e.rs\"]"});
    for excluded in [shares_member_file, is_member] {
        let ready = json!({"items":[excluded]});
        assert!(
            pick(&ready, &runs, &Policy::default()).is_none(),
            "{excluded}"
        );
    }
    let ready = json!({"items":[free]});
    assert_eq!(
        pick(&ready, &runs, &Policy::default()).unwrap().key,
        "plangraph:EPSILON-1"
    );
}
#[test]
fn corrupt_receipts_do_not_stall_and_only_live_ticks_prune_terminal_receipts() {
    let state = tempfile::tempdir().unwrap();
    let path = |name| {
        let dir = state.path().join(name);
        fs::create_dir(&dir).unwrap();
        dir.join("receipt.json")
    };
    let bad = path("launch-bad");
    fs::write(&bad, "{").unwrap();
    let legacy = path("launch-legacy");
    crate::atomic::write(&legacy, br#"{"run_id":"run-legacy","item_key":"p:A"}"#).unwrap();
    let done = path("launch-done");
    super::super::receipts::write_admission(
        &done,
        &json!({"run_id":"run-done","item_key":"p:B"}),
        &BTreeMap::from([("p:B".into(), 16)]),
    )
    .unwrap();
    let runs = [
        json!({"run_id":"run-legacy","role":"implement","status":"failed","ended":2.0,
            "exit_code":7,"reason":"no_commit: no new commit"}),
        json!({"run_id":"run-done","status":"completed"}),
    ];
    let keeper = Keeper { env: &Env::new() };
    assert!(
        super::super::receipts::associations(state.path(), &runs, true, &keeper)
            .unwrap()
            .is_empty()
    );
    assert!(done.exists() && legacy.exists());
    assert!(
        super::super::receipts::associations(state.path(), &runs, false, &keeper)
            .unwrap()
            .is_empty()
    );
    assert!(!done.exists() && !legacy.exists() && bad.exists());
}
#[test]
fn finished_writers_without_identity_do_not_consume_capacity_or_ram() {
    let p = Policy::default();
    let f: HostFacts = serde_json::from_value(json!({"host":"dell",
        "free_ram_bytes":4000000000u64,"free_disk_bytes":20000000000u64,
        "quota_remaining_percent":80,"observed_at":1000}))
    .unwrap();
    let runs: Vec<Run> = ["stalled", "stalled_no_leg", "terminated_after_answer"]
        .into_iter()
        .map(|status| {
            serde_json::from_value(json!({"run_id":status,
            "host":"dell","role":"implement","status":status,
            "item_key":null,"started":null}))
            .unwrap()
        })
        .collect();
    let actual = apply_facts(f, &runs, &p, 1001, false, None, None).unwrap();
    assert_eq!(actual.running_writers, 0);
    assert_eq!(actual.free_ram_bytes, 4000000000);
    assert_eq!(admit(&actual, &p), Admission::Admit);
    assert!(pick(&json!({"items":[{"key":"p:A"}]}), &runs, &p).is_some());
}
#[test]
fn reused_ram_sample_reserves_every_post_sample_writer() {
    let p = Policy::default();
    let f: HostFacts = serde_json::from_value(json!({"host":"dell","free_ram_bytes":8000000000u64,
        "free_disk_bytes":20000000000u64,"quota_remaining_percent":80,"observed_at":1000}))
    .unwrap();
    let a = Run {
        host: "dell".into(),
        item_key: "p:A".into(),
        run_id: "run-a".into(),
        role: "implement".into(),
        status: "running".into(),
        started: Some(1001.0),
        ..Run::default()
    };
    let one = apply_facts(
        f.clone(),
        std::slice::from_ref(&a),
        &p,
        1120,
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(one.free_ram_bytes, 4000000000);
    assert_eq!(admit(&one, &p), Admission::Admit);
    let b = Run {
        run_id: "run-b".into(),
        started: Some(1121.0),
        ..a.clone()
    };
    let two = apply_facts(
        f.clone(),
        &[a.clone(), b.clone()],
        &p,
        1240,
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(two.free_ram_bytes, 0);
    assert_eq!(admit(&two, &p), Admission::Refuse("ram".into()));
    let parked = serde_json::from_value::<Run>(json!({
        "run_id":"run-parked", "host": f.host, "item_key": "p:A",
        "role": "implement", "status": "waiting", "writer_place_released": true,
        "started":1121.0
    }))
    .unwrap();
    assert!(parked.holds("p:A") && parked.writer());
    let available = apply_facts(f.clone(), &[parked], &p, 1240, false, None, None).unwrap();
    assert_eq!(available.running_writers, 0);
    assert_eq!(available.free_ram_bytes, f.free_ram_bytes);
    let refreshed = HostFacts {
        observed_at: 1240,
        free_ram_bytes: 4000000000,
        ..f
    };
    let fresh = apply_facts(refreshed, &[a, b], &p, 1241, false, None, None).unwrap();
    assert_eq!(admit(&fresh, &p), Admission::Admit);
}
#[test]
fn facts_use_real_flags_counts_aliases_and_quota_freshness() {
    let mut p = Policy::default();
    p.host_aliases.insert("box.example".into(), "dell".into());
    let f: HostFacts = serde_json::from_value(
        json!({"host":"dell","free_ram_bytes":8000000000u64,"free_disk_bytes":20000000000u64,
        "quota_remaining_percent":80,"observed_at":1000,"running_writers":0,"kill_switch":false}),
    )
    .unwrap();
    let r = Run {
        host: "box.example".into(),
        status: "running".into(),
        role: "implement".into(),
        ..Run::default()
    };
    let actual = apply_facts(f.clone(), &[r], &p, 1001, true, Some("box.example"), None).unwrap();
    assert_eq!(actual.running_writers, 1);
    assert_eq!(admit(&actual, &p), Admission::Refuse("kill_switch".into()));
    assert!(apply_facts(f.clone(), &[], &p, 1001, false, Some("other"), None).is_err());
    let stale = json!([{"provider":"codex","connection_id":"a","window_key":"day","created_at":1,"remaining_percentage":99}]);
    p.quota_max_age_seconds = 100;
    // A stale row is no reading: the sample keeps its own quota, which is above the floor.
    let actual = apply_facts(f, &[], &p, 1001, false, None, Some(&stale)).unwrap();
    assert_eq!(actual.quota_remaining_percent, Some(80.0));
    assert_eq!(admit(&actual, &p), Admission::Admit);
}
