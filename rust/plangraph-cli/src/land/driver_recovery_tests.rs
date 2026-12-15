use super::*;

/// A replay range needs a green writer receipt on the same head as its accepted review.
#[test]
fn native_batches_require_exact_passing_writer_checks() {
    let fixture = Fixture::new();
    let home = fixture.data.path();
    let base = &fixture.main.tip;
    let head = "a".repeat(40);
    let writer = home.join(".local/state/plangraph/runs/run-exactwriter");
    std::fs::create_dir_all(&writer).unwrap();
    let mut review = json!({
        "verdict": "ACCEPT", "head": head,
        "head_acceptance": {"head": head, "seat_runs": ["run-review"]},
    });
    let save = |review: &Value| {
        let record = json!({
            "run_id": "run-exactwriter",
            "run_kind": "native-codex",
            "repo": fixture.fx.path(),
            "admitted_base_sha": base,
            "reviews": [review],
        });
        std::fs::write(writer.join("record.json"), record.to_string()).unwrap();
        crate::land::own_replay::native_batches(home, fixture.fx.path()).unwrap()
    };
    assert!(save(&review).is_empty(), "missing checks must refuse");
    review["head_acceptance"]["fast_checks"] = json!({"head": "b".repeat(40), "status": "passed"});
    assert!(save(&review).is_empty(), "stale checks must refuse");
    review["head_acceptance"]["fast_checks"] = json!({"head": head, "status": "failed"});
    assert!(save(&review).is_empty(), "red checks must refuse");
    review["head_acceptance"]["fast_checks"]["status"] = json!("passed");
    review["verdict"] = json!("REQUEST_CHANGES");
    assert!(save(&review).is_empty(), "rejected review must refuse");
    review["verdict"] = json!("ACCEPT");
    assert_eq!(
        save(&review)[&head].writer.as_deref(),
        Some("run-exactwriter")
    );
}

/// An empty review route only admits the writer's exact checked head, even without an answers directory.
#[test]
fn check_only_admission_binds_the_writer_the_head_and_the_range() {
    let fixture = Fixture::new();
    let home = fixture.data.path();
    let base = &fixture.main.tip;
    let head = "a".repeat(40);
    let writer = home.join(".local/state/plangraph/runs/run-exactwriter");
    std::fs::create_dir_all(&writer).unwrap();
    let mut record = json!({
        "run_id": "run-exactwriter", "run_kind": "native-codex", "repo": fixture.fx.path(),
        "admitted_base_sha": base, "final_head": head,
        "review_status": "deferred_to_batch_seat", "review_causes": [{"reason":"limited"}],
        "writer_checks_only": {"head": head, "accepted_at": 100},
        "fast_checks": {"head": head, "status":"failed"},
    });
    let save = |record: &Value| {
        std::fs::write(writer.join("record.json"), record.to_string()).unwrap();
        crate::land::own_replay::native_batches(home, fixture.fx.path()).unwrap()
    };
    assert!(save(&record).is_empty());
    record["fast_checks"]["status"] = json!("passed");
    let batches = save(&record);
    let mut part = crate::land::build_tests::part(1, &head, None);
    assert!(crate::land::own_replay::bind_part(&batches, &mut part));
    let gate =
        accept::AcceptGate::new(home.join("absent-answers"), "").with_native_batches(&batches);
    assert_eq!(
        accept::require(&gate, &[part.clone()]).unwrap()[0].rule,
        "writer-checks-only"
    );
    part.own_base = Some("b".repeat(40));
    assert!(accept::require(&gate, &[part]).is_err());
}

/// A red train leaves its writer and exact failed head parked across driver invocations.
#[test]
fn red_part_stays_parked_after_source_train_leaves_the_request() {
    let mut fixture = Fixture::new();
    let red = fixture.add(
        "red",
        &[1, 2],
        Ci::Red {
            hints: vec![2],
            log: "FAILED tests/test_train.py::test_part - failure".into(),
        },
    );
    let home = fixture.data.path();
    let pace_path = home.join("pace.json");
    let mut pace = Pace::read(&pace_path).unwrap();
    let writer = home.join(".local/state/plangraph/runs/run-originalwriter");
    std::fs::create_dir_all(&writer).unwrap();
    std::fs::write(
        writer.join("record.json"),
        json!({
            "run_id": "run-originalwriter",
            "run_kind": "native-codex",
            "repo": fixture.fx.path(),
            "admitted_base_sha": red.base,
            "reviews": [{
                "verdict": "ACCEPT",
                "head": red.parts[1].head,
                "head_acceptance": {
                    "head": red.parts[1].head,
                    "seat_runs": [red.parts[1].receipt.run_id],
                    "fast_checks": {"head": red.parts[1].head, "status": "passed"},
                },
            }],
        })
        .to_string(),
    )
    .unwrap();
    fixture.request.batches =
        crate::land::own_replay::native_batches(home, fixture.fx.path()).unwrap();
    let output = drive_with_pace(
        fixture.fx.path(),
        &fixture.request,
        &fixture.main,
        Some((home, &mut pace)),
    )
    .unwrap();
    let parked = &output["evicted"][0];
    assert_eq!(parked["writer_run"], "run-originalwriter");
    assert_eq!(parked["part_receipt"], json!(red.parts[1].receipt));
    assert_eq!(parked["tests"], json!(["tests/test_train.py::test_part"]));
    assert_eq!(parked["head"], red.parts[1].head);
    let replacement: Manifest =
        cli::read(output["candidates"][0]["manifest"].as_str().unwrap()).unwrap();
    fixture.main.tip = replacement.train_sha;
    g(
        fixture.fx.path(),
        &["update-ref", "refs/remotes/origin/main", &fixture.main.tip],
    );
    let ready = home.join("ready.json");
    std::fs::write(
        &ready,
        serde_json::to_vec(&vec![PartIn::from(&red.parts[1])]).unwrap(),
    )
    .unwrap();
    fixture.request.trains.clear();
    fixture.request.admission = Some(Capacity {
        ready,
        free_hosts: 2,
        free_runners: 2,
        publish: false,
    });
    pace.save(&pace_path).unwrap();
    let mut pace = Pace::read(&pace_path).unwrap();
    let next = drive_with_pace(
        fixture.fx.path(),
        &fixture.request,
        &fixture.main,
        Some((home, &mut pace)),
    )
    .unwrap();
    assert_eq!(next["action"], "wait");
}
